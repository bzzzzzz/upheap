//! The push to Jira, run by the `jira` tick job after the account check: each item that changed in a linked heap is
//! made a child issue of the heap's epic, or brought up to date, and its status is moved to the category its state
//! maps to.
//!
//! The job's lease is the only lock: no two pushes run at once, on any number of instances, so a row needs none of
//! its own. A row is deleted only if its `changed_at` is still the value the pass read, so a change made while the
//! item was being pushed stays for the next tick.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use domain::HeapId;
use domain::heap::Heap;
use domain::item::{Item, StateKind};
use domain::permission::Permission;
use domain::user::Email;
use store::StoreError;
use store::jira_links::{HeapLink, IssueLink};
use store::jira_outbox::OutboxRow;

use crate::Services;
use crate::auth::sha256_hex;
use crate::jira::{JiraSettings, with_causes};

/// How many outbox rows one pass reads.
const BATCH: u64 = 50;
/// How many pushes of an item may fail before it is left alone until it changes again.
const MAX_ATTEMPTS: u32 = 5;
/// How long into the job's budget a pass starts new items; the rest wait for the next tick.
const START_NEW_ITEMS_FOR: Duration = Duration::from_secs(15);
/// The longest summary Jira takes, in characters.
const MAX_SUMMARY_CHARS: usize = 255;

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PushSummary {
    /// Items brought up to date in Jira.
    pub pushed: u32,
    /// Items whose push failed, to be tried again.
    pub failed: u32,
    /// Items read and not reached in the time, or held back because their link's owner lost access.
    pub left: u32,
}

/// Why a pass stopped before its end. A failure of one item doesn't: it is stored on its link.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PushError {
    /// Jira refused the account or is rate limiting it: the rest would meet the same answer.
    #[error("{}", with_causes(.0))]
    Jira(jira::JiraError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Why one item couldn't be pushed.
#[derive(Debug, thiserror::Error)]
enum ItemError {
    #[error("{}", with_causes(.0))]
    Jira(#[from] jira::JiraError),
    #[error("no transition to a {target} status from {from}")]
    NoTransition { target: &'static str, from: String },
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What became of a row.
enum Handled {
    /// The item is in Jira as it is here.
    Pushed,
    /// Nothing is to be done for the item, and its row is gone.
    Dropped,
}

/// The status category an item's state maps to, in Jira's words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    ToDo,
    InProgress,
    Done,
}

impl Target {
    fn of(state: StateKind) -> Self {
        match state {
            StateKind::Open => Self::ToDo,
            StateKind::InProgress | StateKind::Blocked => Self::InProgress,
            StateKind::Done | StateKind::WontDo | StateKind::Became => Self::Done,
        }
    }

    /// The category's key in Jira.
    const fn key(self) -> &'static str {
        match self {
            Self::ToDo => "new",
            Self::InProgress => "indeterminate",
            Self::Done => "done",
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::ToDo => "To Do",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        }
    }
}

/// A link met in this pass, and how the pass fared with it.
struct PassLink {
    link: HeapLink,
    /// Whether the owner still has access to the heap.
    usable: bool,
    pushed: u32,
    errored: bool,
}

/// One pass over the outbox.
struct Pass<'a> {
    services: &'a Services,
    settings: &'a JiraSettings,
    /// By heap; `None` for a heap with no link.
    links: HashMap<HeapId, Option<PassLink>>,
    summary: PushSummary,
}

impl Services {
    /// Pushes up to 50 items of the outbox to Jira, the oldest change first, until 15 s of the job's budget have
    /// passed. Does nothing when Jira isn't set up.
    ///
    /// A failure on one item is stored on its link (`last_error`) and counted on its row, and the pass goes on. A
    /// Jira refusal of the account or a rate limit stops it, storing nothing, since the rest would meet the same
    /// answer: the account check catches a revoked token, and the next tick tries again after a rate limit.
    pub(crate) async fn push_to_jira(&self) -> Result<PushSummary, PushError> {
        let Some(settings) = &self.settings.jira else {
            return Ok(PushSummary::default());
        };
        let started = Instant::now();
        let rows = store::jira_outbox::list_pending(&self.db, MAX_ATTEMPTS, BATCH).await?;
        let mut pass = Pass {
            services: self,
            settings,
            links: HashMap::new(),
            summary: PushSummary::default(),
        };
        for (reached, row) in rows.iter().enumerate() {
            if started.elapsed() >= START_NEW_ITEMS_FOR {
                pass.summary.left += count(rows.len() - reached);
                break;
            }
            pass.push_row(row).await?;
        }
        pass.finish().await?;
        tracing::info!(
            pushed = pass.summary.pushed,
            failed = pass.summary.failed,
            left = pass.summary.left,
            "jira push finished"
        );
        Ok(pass.summary)
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Pass<'_> {
    /// Pushes the item of `row`. An item's own failure is stored; one that is the account's ends the pass.
    async fn push_row(&mut self, row: &OutboxRow) -> Result<(), PushError> {
        let item = store::items::find_item(&self.services.db, row.item_id)
            .await?
            .ok_or_else(|| StoreError::corrupt("jira_outbox", &row.item_id.to_string(), "the row has no item"))?;
        let Some(link) = self.link_of(item.heap_id).await? else {
            // The heap was unlinked, or the item moved to one that isn't.
            store::jira_outbox::delete_if_unchanged(&self.services.db, item.id, row.changed_at).await?;
            return Ok(());
        };
        if !link.usable {
            self.summary.left += 1;
            return Ok(());
        }
        let link = link.link.clone();
        match self.push_item(&item, &link, row).await {
            Ok(Handled::Pushed) => {
                self.summary.pushed += 1;
                if let Some(Some(met)) = self.links.get_mut(&item.heap_id) {
                    met.pushed += 1;
                }
                Ok(())
            }
            Ok(Handled::Dropped) => Ok(()),
            Err(ItemError::Store(error)) => Err(error.into()),
            Err(ItemError::Jira(
                error @ (jira::JiraError::Unauthorized { .. } | jira::JiraError::RateLimited { .. }),
            )) => Err(PushError::Jira(error)),
            Err(error) => self.record_failure(&item, &link, &error).await,
        }
    }

    async fn record_failure(&mut self, item: &Item, link: &HeapLink, error: &ItemError) -> Result<(), PushError> {
        let db = &self.services.db;
        let name = match store::jira_links::find_issue_link(db, item.id).await? {
            Some(issue) => issue.issue_key,
            None => item.key.to_string(),
        };
        let message = format!("{name}: {error}");
        tracing::warn!(item_id = %item.id, heap_id = %item.heap_id, %message, "can't push an item to Jira");
        store::jira_outbox::record_attempt(db, item.id).await?;
        store::jira_links::record_link_error(db, link.heap_id, &message).await?;
        self.summary.failed += 1;
        if let Some(Some(met)) = self.links.get_mut(&item.heap_id) {
            met.errored = true;
        }
        Ok(())
    }

    /// The link of `heap_id`, read and checked the first time the pass meets it: `None` when the heap has none. When
    /// the owner lost access, the link's `last_error` says so, and its rows stay for a later tick.
    async fn link_of(&mut self, heap_id: HeapId) -> Result<Option<&PassLink>, StoreError> {
        if !self.links.contains_key(&heap_id) {
            let db = &self.services.db;
            let met = match store::jira_links::find_heap_link(db, heap_id).await? {
                Some(link) => {
                    let usable = self.owner_has_access(&link).await?;
                    if !usable {
                        store::jira_links::record_link_error(db, heap_id, "the owner lost access to the heap").await?;
                    }
                    Some(PassLink {
                        link,
                        usable,
                        pushed: 0,
                        errored: !usable,
                    })
                }
                None => None,
            };
            self.links.insert(heap_id, met);
        }
        Ok(self.links.get(&heap_id).and_then(Option::as_ref))
    }

    /// Whether `link` was made by the owner of the sync, who still may configure the heap.
    async fn owner_has_access(&self, link: &HeapLink) -> Result<bool, StoreError> {
        let db = &self.services.db;
        let owner: &Email = &self.settings.owner;
        let Some(user) = store::users::find_user(db, link.linked_by).await? else {
            return Ok(false);
        };
        let heap: Option<Heap> = store::heaps::find_heap(db, link.heap_id).await?;
        let Some(heap) = heap.filter(|_| user.email == *owner) else {
            return Ok(false);
        };
        Ok(store::teams::find_membership(db, heap.team_id, user.id)
            .await?
            .is_some_and(|membership| Permission::ConfigureHeap.is_granted_to(membership.role)))
    }

    /// Brings the item's issue up to date, making it first if it has none, and deletes the row.
    async fn push_item(&self, item: &Item, link: &HeapLink, row: &OutboxRow) -> Result<Handled, ItemError> {
        let db = &self.services.db;
        let client = &self.settings.client;
        let summary = cut_summary(item.title.as_str());
        let context = item.description.as_ref().map(|description| description.as_str());
        let (issue_id, current) = match store::jira_links::find_issue_link(db, item.id).await? {
            None if item.is_closed() => {
                store::jira_outbox::delete_if_unchanged(db, item.id, row.changed_at).await?;
                return Ok(Handled::Dropped);
            }
            None => {
                let created = client
                    .create_issue(&jira::NewIssue {
                        project_id: &link.project_id,
                        issue_type: &link.issue_type,
                        parent_id: &link.epic_id,
                        summary,
                        description: context.map(jira::markdown_to_adf),
                    })
                    .await?;
                let issue_link = IssueLink {
                    issue_id: created.id.clone(),
                    issue_key: created.key,
                    description_hash: description_hash(context),
                };
                store::jira_links::insert_issue_link(db, item.id, &issue_link, self.services.now()).await?;
                let issue = client.load_issue(&created.id, "status").await?;
                (created.id, issue.fields.status)
            }
            Some(issue_link) => {
                let issue = match client.load_issue(&issue_link.issue_id, "summary,status,parent").await {
                    Ok(issue) => issue,
                    Err(jira::JiraError::NotFound) => {
                        // Deleted in Jira, and not made again; its issue link stays.
                        store::jira_outbox::delete_if_unchanged(db, item.id, row.changed_at).await?;
                        return Ok(Handled::Dropped);
                    }
                    Err(error) => return Err(error.into()),
                };
                self.edit_issue(item, link, &issue_link, &issue, summary, context)
                    .await?;
                (issue_link.issue_id, issue.fields.status)
            }
        };
        self.move_status(item, &issue_id, current).await?;
        store::jira_outbox::delete_if_unchanged(db, item.id, row.changed_at).await?;
        Ok(Handled::Pushed)
    }

    /// Writes what differs between the item and `issue`: the summary, the description (by the hash of the context
    /// last written), and the parent when the heap was linked to another epic.
    async fn edit_issue(
        &self,
        item: &Item,
        link: &HeapLink,
        issue_link: &IssueLink,
        issue: &jira::Issue,
        summary: &str,
        context: Option<&str>,
    ) -> Result<(), ItemError> {
        let hash = description_hash(context);
        let description_changed = hash != issue_link.description_hash;
        let edit = jira::IssueEdit {
            summary: (issue.fields.summary.as_deref() != Some(summary)).then_some(summary),
            description: description_changed.then(|| context.map_or(serde_json::Value::Null, jira::markdown_to_adf)),
            parent_id: (issue.fields.parent.as_ref().map(|parent| parent.id.as_str()) != Some(link.epic_id.as_str()))
                .then_some(link.epic_id.as_str()),
        };
        if edit.is_empty() {
            return Ok(());
        }
        self.settings.client.edit_issue(&issue.id, &edit).await?;
        if description_changed {
            store::jira_links::set_description_hash(&self.services.db, item.id, &hash, self.services.now()).await?;
        }
        Ok(())
    }

    /// Moves the issue to a status of the category the item's state maps to, unless it is in one already. `current`
    /// is the issue's status as Jira just said.
    async fn move_status(&self, item: &Item, issue_id: &str, current: Option<jira::Status>) -> Result<(), ItemError> {
        let kind = item.state.kind();
        let target = Target::of(kind);
        if current
            .as_ref()
            .is_some_and(|status| status.category.key == target.key())
        {
            return Ok(());
        }
        let client = &self.settings.client;
        let transitions = client.list_transitions(issue_id).await?;
        let Some(transition) = transitions
            .iter()
            .find(|transition| transition.to.category.key == target.key())
        else {
            return Err(ItemError::NoTransition {
                target: target.name(),
                from: current.map(|status| status.name).unwrap_or_default(),
            });
        };
        let resolution = (target == Target::Done)
            .then(|| transition.fields.get("resolution"))
            .flatten()
            .and_then(|field| {
                let wanted = if kind == StateKind::WontDo { "Won't Do" } else { "Done" };
                field.allowed_values.iter().find(|value| value.name == wanted)
            });
        client
            .transition_issue(issue_id, &transition.id, resolution.map(|value| value.id.as_str()))
            .await?;
        Ok(())
    }

    /// For each link with an item pushed and no error in this pass, records the pass.
    async fn finish(&self) -> Result<(), StoreError> {
        for met in self.links.values().flatten() {
            if met.pushed > 0 && !met.errored {
                store::jira_links::record_link_pass(&self.services.db, met.link.heap_id, self.services.now()).await?;
            }
        }
        Ok(())
    }
}

/// `title` cut to the summary's longest length, on a character boundary.
fn cut_summary(title: &str) -> &str {
    match title.char_indices().nth(MAX_SUMMARY_CHARS) {
        Some((end, _)) => &title[..end],
        None => title,
    }
}

/// The SHA-256 in lowercase hex of the context Markdown written as the description; empty for none.
fn description_hash(context: Option<&str>) -> String {
    context.map(sha256_hex).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_title_is_cut_on_a_character_boundary() {
        let title = "é".repeat(300);

        let summary = cut_summary(&title);

        assert_eq!(summary.chars().count(), MAX_SUMMARY_CHARS);
        assert_eq!(cut_summary("short"), "short");
    }
}
