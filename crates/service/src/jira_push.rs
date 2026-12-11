//! The push to Jira, run by the `jira` tick job after the account check: each item that changed in a linked heap is
//! made a child issue of the heap's epic, or brought up to date, and its status is moved to the category its state
//! maps to.
//!
//! The job's lease is the only lock: no two pushes run at once, on any number of instances, so a row needs none of
//! its own. A row is deleted only if its `changed_at` is still the value the pass read, so a change made while the
//! item was being pushed stays for the next tick.
//!
//! What ends a pass: a Jira call is never started after the pass's deadline, which counts from the start of the job,
//! and a call that isn't a create is cut off at a later one, still inside the job's budget. A create is the exception:
//! it runs in a task that nothing cuts off, and may take as long as the client takes (a `429` waited out twice), so
//! the job doesn't release its lease when it runs over its budget. A pass that meets what would be met again by the
//! next item (the account refused, rate limiting, a network failure, a `5xx`) stops, and stores the error on the
//! link of the row it met it on, so the stall shows. It counts no attempt on that row, unless the `5xx` answered a
//! write: a row whose own write always fails would otherwise head every pass for ever, so it counts, and leaves the
//! pass after five. A refusal about the item itself (a `4xx`) counts an attempt and is stored on its link, and the
//! pass goes on.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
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
/// How long into the job's budget a pass starts a Jira call; the rest waits for the next tick.
const CALLS_FOR: Duration = Duration::from_secs(8);
/// How long into the job's budget a call that isn't a create may run: one is cut off then, and tried again on the
/// next tick, so the pass ends inside the 20 s budget. A call may take much longer than the client's 10 s timeout, as
/// the client waits out up to two rate limits of 5 s each. A create isn't cut off (see [`Pass::create_issue`]).
const CALLS_END: Duration = Duration::from_secs(18);
/// The longest summary Jira takes, in characters.
const MAX_SUMMARY_CHARS: usize = 255;

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PushSummary {
    /// Items brought up to date in Jira.
    pub pushed: u32,
    /// Items whose push failed, to be tried again.
    pub failed: u32,
    /// Items read and not reached in the time, or held back because their link's owner lost access, or whose
    /// push stopped for lack of time or a transient failure of Jira.
    pub left: u32,
}

/// Why a pass stopped before its end. A failure of one item doesn't: it is stored on its link.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PushError {
    /// Jira refused the account, is rate limiting it, or couldn't be reached or answered with a `5xx`: the rest would
    /// meet the same answer.
    #[error("{}", with_causes(.0))]
    Jira(jira::JiraError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Why one item couldn't be pushed.
#[derive(Debug, thiserror::Error)]
enum ItemError {
    /// `write` is whether the call was a create, an edit or a transition.
    #[error("{}", with_causes(.error))]
    Jira { error: jira::JiraError, write: bool },
    #[error("no transition to a {target} status from {from}")]
    NoTransition { target: &'static str, from: String },
    /// The pass's deadline came before this call.
    #[error("the pass ran out of time")]
    OutOfTime,
    #[error("the task making an issue failed: {0}")]
    Task(String),
    /// The task making an issue was cancelled, as the runtime shuts down.
    #[error("the task making an issue was cancelled")]
    Cancelled,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Whether a pass goes on after a row.
enum Flow {
    Continue,
    /// The row stays, nothing counted: no time for it.
    Stop,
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
    /// Rows deleted: pushed, or nothing to push.
    handled: u32,
    errored: bool,
}

/// One pass over the outbox.
struct Pass<'a> {
    services: &'a Services,
    settings: &'a JiraSettings,
    /// When the pass starts no more Jira calls.
    deadline: Instant,
    /// When a call that isn't a create is cut off.
    calls_end: Instant,
    /// By heap; `None` for a heap with no link.
    links: HashMap<HeapId, Option<PassLink>>,
    summary: PushSummary,
}

impl Services {
    /// Pushes up to 50 items of the outbox to Jira, the oldest change first, until 8 s after `started`, the start of
    /// the job. Does nothing when Jira isn't set up.
    ///
    /// A refusal about one item is stored on its link (`last_error`) and counted on its row, and the pass goes on. A
    /// refusal of the account, a rate limit, a network failure or a `5xx` stops it, since the rest would meet the same
    /// answer. The error is stored on the row's link, and counts as an attempt on the row only when a `5xx` answered
    /// a write. The rows of a link whose owner lost access
    /// aren't read, so they can't take the place of other heaps' rows; they count as left.
    pub(crate) async fn push_to_jira(&self, started: Instant) -> Result<PushSummary, PushError> {
        let Some(settings) = &self.settings.jira else {
            return Ok(PushSummary::default());
        };
        let mut pass = Pass {
            services: self,
            settings,
            deadline: started + CALLS_FOR,
            calls_end: started + CALLS_END,
            links: HashMap::new(),
            summary: PushSummary::default(),
        };
        // One link a linked heap, and one owner: the links are few.
        for link in store::jira_links::list_all_heap_links(&self.db).await? {
            pass.meet(link).await?;
        }
        let held = pass.held_heaps();
        pass.summary.left +=
            u32::try_from(store::jira_outbox::count_pending_in_heaps(&self.db, MAX_ATTEMPTS, &held).await?)
                .unwrap_or(u32::MAX);
        let rows = store::jira_outbox::list_pending(&self.db, MAX_ATTEMPTS, BATCH, &held).await?;
        let mut stopped = Ok(());
        for (reached, row) in rows.iter().enumerate() {
            let flow = if Instant::now() >= pass.deadline {
                Ok(Flow::Stop)
            } else {
                pass.push_row(row).await
            };
            match flow {
                Ok(Flow::Continue) => {}
                Ok(Flow::Stop) => {
                    pass.summary.left += count(rows.len() - reached);
                    break;
                }
                Err(error) => {
                    pass.summary.left += count(rows.len() - reached);
                    stopped = Err(error);
                    break;
                }
            }
        }
        pass.finish().await?;
        tracing::info!(
            pushed = pass.summary.pushed,
            failed = pass.summary.failed,
            left = pass.summary.left,
            "jira push finished"
        );
        stopped.map(|()| pass.summary)
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Pass<'_> {
    /// Pushes the item of `row`. An item's own failure is stored; one that is the account's or Jira's ends the pass.
    async fn push_row(&mut self, row: &OutboxRow) -> Result<Flow, PushError> {
        let item = store::items::find_item(&self.services.db, row.item_id)
            .await?
            .ok_or_else(|| StoreError::corrupt("jira_outbox", &row.item_id.to_string(), "the row has no item"))?;
        let Some(link) = self.link_of(item.heap_id).await? else {
            // The heap was unlinked, or the item moved to one that isn't.
            store::jira_outbox::delete_if_unchanged(&self.services.db, item.id, row.changed_at).await?;
            return Ok(Flow::Continue);
        };
        if !link.usable {
            self.summary.left += 1;
            return Ok(Flow::Continue);
        }
        let link = link.link.clone();
        match self.push_item(&item, &link, row).await {
            Ok(Handled::Pushed) => {
                self.summary.pushed += 1;
                self.met(item.heap_id, |met| {
                    met.pushed += 1;
                    met.handled += 1;
                });
                Ok(Flow::Continue)
            }
            Ok(Handled::Dropped) => {
                self.met(item.heap_id, |met| met.handled += 1);
                Ok(Flow::Continue)
            }
            Err(ItemError::OutOfTime | ItemError::Cancelled) => Ok(Flow::Stop),
            Err(ItemError::Store(error)) => Err(error.into()),
            Err(error) => {
                let stops = matches!(&error, ItemError::Jira { error, .. } if stops_the_pass(error));
                // A `5xx` to a write counts, or a row whose write always fails would head every pass for ever.
                let counts =
                    !stops || matches!(&error, ItemError::Jira { error, write: true } if error.is_server_error());
                self.record_failure(&item, &link, &error, counts).await?;
                match error {
                    ItemError::Jira { error, .. } if stops => Err(PushError::Jira(error)),
                    _ => {
                        self.summary.failed += 1;
                        Ok(Flow::Continue)
                    }
                }
            }
        }
    }

    fn met(&mut self, heap_id: HeapId, change: impl FnOnce(&mut PassLink)) {
        if let Some(Some(met)) = self.links.get_mut(&heap_id) {
            change(met);
        }
    }

    /// Stores `error` on the link, and counts an attempt on the item's row when `counts`.
    async fn record_failure(
        &mut self,
        item: &Item,
        link: &HeapLink,
        error: &ItemError,
        counts: bool,
    ) -> Result<(), PushError> {
        let db = &self.services.db;
        let name = match store::jira_links::find_issue_link(db, item.id).await? {
            Some(issue) => issue.issue_key,
            None => item.key.to_string(),
        };
        let message = format!("{name}: {error}");
        tracing::warn!(item_id = %item.id, heap_id = %item.heap_id, %message, "can't push an item to Jira");
        if counts {
            store::jira_outbox::record_attempt(db, item.id).await?;
        }
        store::jira_links::record_link_error(db, link.heap_id, &message).await?;
        self.met(item.heap_id, |met| met.errored = true);
        Ok(())
    }

    /// The link of `heap_id`, read and checked the first time the pass meets it: `None` when the heap has none. When
    /// the owner lost access, the link's `last_error` says so, and its rows stay for a later tick.
    async fn link_of(&mut self, heap_id: HeapId) -> Result<Option<&PassLink>, StoreError> {
        if !self.links.contains_key(&heap_id) {
            match store::jira_links::find_heap_link(&self.services.db, heap_id).await? {
                Some(link) => self.meet(link).await?,
                None => {
                    self.links.insert(heap_id, None);
                }
            }
        }
        Ok(self.links.get(&heap_id).and_then(Option::as_ref))
    }

    /// Checks `link`'s owner and remembers the link for the pass. When the owner lost access, says so on the link.
    async fn meet(&mut self, link: HeapLink) -> Result<(), StoreError> {
        let heap_id = link.heap_id;
        let usable = self.owner_has_access(&link).await?;
        if !usable {
            store::jira_links::record_link_error(&self.services.db, heap_id, "the owner lost access to the heap")
                .await?;
        }
        self.links.insert(
            heap_id,
            Some(PassLink {
                link,
                usable,
                pushed: 0,
                handled: 0,
                errored: !usable,
            }),
        );
        Ok(())
    }

    /// The heaps met whose link can't be used this pass.
    fn held_heaps(&self) -> Vec<HeapId> {
        self.links
            .iter()
            .filter(|(_, met)| met.as_ref().is_some_and(|met| !met.usable))
            .map(|(heap_id, _)| *heap_id)
            .collect()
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

    /// Runs a read of Jira, cut off at the end of the pass's calls ([`ItemError::OutOfTime`]).
    async fn read<T>(&self, call: impl Future<Output = Result<T, jira::JiraError>>) -> Result<T, ItemError> {
        self.bounded(call, false).await
    }

    /// Runs an edit or a transition, cut off like a read. Cutting one off loses nothing: the next pass finds the
    /// issue as it is and writes what is still to write.
    async fn write<T>(&self, call: impl Future<Output = Result<T, jira::JiraError>>) -> Result<T, ItemError> {
        self.bounded(call, true).await
    }

    async fn bounded<T>(
        &self,
        call: impl Future<Output = Result<T, jira::JiraError>>,
        write: bool,
    ) -> Result<T, ItemError> {
        match tokio::time::timeout_at(self.calls_end.into(), call).await {
            Ok(answer) => answer.map_err(|error| ItemError::Jira { error, write }),
            Err(_) => Err(ItemError::OutOfTime),
        }
    }

    /// Fails with [`ItemError::OutOfTime`] when the deadline has passed: called before every Jira call.
    fn in_time(&self) -> Result<(), ItemError> {
        if Instant::now() >= self.deadline {
            return Err(ItemError::OutOfTime);
        }
        Ok(())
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
                self.in_time()?;
                let created = self.create_issue(item, link, summary, context).await?;
                self.in_time()?;
                let issue = self.read(client.load_issue(&created, "status")).await?;
                (created, issue.fields.status)
            }
            Some(issue_link) => {
                self.in_time()?;
                let issue = match self
                    .read(client.load_issue(&issue_link.issue_id, "summary,status,parent"))
                    .await
                {
                    Ok(issue) => issue,
                    Err(ItemError::Jira {
                        error: jira::JiraError::NotFound,
                        ..
                    }) => {
                        // Deleted in Jira, and not made again; its issue link stays.
                        store::jira_outbox::delete_if_unchanged(db, item.id, row.changed_at).await?;
                        return Ok(Handled::Dropped);
                    }
                    Err(error) => return Err(error),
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

    /// Makes the item's issue and stores that it became it; returns the issue's ID.
    ///
    /// The two steps run in a task of their own that this future only awaits. If the future is dropped between them
    /// (the job's timeout, or a caller that went away), the task still stores the link, so the next pass finds the
    /// issue and edits it instead of making a second one. The task may outlive the job's budget, though: the client
    /// waits out up to two rate limits, so a create started just before the pass's deadline can take about 40 s. The
    /// job therefore keeps its lease when it runs over, which ends 60 s after the budget, so no other run starts a
    /// create for the same item meanwhile. A failure of the store itself, with the issue made, is the one case left
    /// that makes a duplicate; the database being down at that moment is what it takes.
    async fn create_issue(
        &self,
        item: &Item,
        link: &HeapLink,
        summary: &str,
        context: Option<&str>,
    ) -> Result<String, ItemError> {
        let client = Arc::clone(&self.settings.client);
        let db = self.services.db.clone();
        let now = self.services.now();
        let (item_id, project_id, issue_type, epic_id) = (
            item.id,
            link.project_id.clone(),
            link.issue_type.clone(),
            link.epic_id.clone(),
        );
        let (summary, context) = (summary.to_owned(), context.map(str::to_owned));
        tokio::spawn(async move {
            let created = client
                .create_issue(&jira::NewIssue {
                    project_id: &project_id,
                    issue_type: &issue_type,
                    parent_id: &epic_id,
                    summary: &summary,
                    description: context.as_deref().map(jira::markdown_to_adf),
                })
                .await
                .map_err(|error| ItemError::Jira { error, write: true })?;
            let issue_link = IssueLink {
                issue_id: created.id.clone(),
                issue_key: created.key,
                description_hash: description_hash(context.as_deref()),
            };
            store::jira_links::insert_issue_link(&db, item_id, &issue_link, now).await?;
            Ok::<_, ItemError>(created.id)
        })
        .await
        .map_err(|error| {
            if error.is_cancelled() {
                ItemError::Cancelled
            } else {
                ItemError::Task(error.to_string())
            }
        })?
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
        self.in_time()?;
        self.write(self.settings.client.edit_issue(&issue.id, &edit)).await?;
        if description_changed {
            store::jira_links::set_description_hash(&self.services.db, item.id, hash.as_deref(), self.services.now())
                .await?;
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
        self.in_time()?;
        let transitions = self.read(client.list_transitions(issue_id)).await?;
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
        self.in_time()?;
        self.write(client.transition_issue(issue_id, &transition.id, resolution.map(|value| value.id.as_str())))
            .await?;
        Ok(())
    }

    /// For each link that fared well in this pass: records the pass when an item was pushed, and clears a stale
    /// error when something was pushed or dropped and no row of the heap is left with failed attempts.
    async fn finish(&self) -> Result<(), StoreError> {
        let db = &self.services.db;
        for met in self.links.values().flatten().filter(|met| !met.errored) {
            if met.pushed > 0 {
                store::jira_links::record_link_pass(db, met.link.heap_id, self.services.now()).await?;
            }
            if met.handled > 0 && !store::jira_outbox::has_failing_rows_in_heap(db, met.link.heap_id).await? {
                store::jira_links::clear_link_error(db, met.link.heap_id).await?;
            }
        }
        Ok(())
    }
}

/// Whether `error` would be met again by the next item: the account is refused, or Jira is rate limiting, can't be
/// reached or is failing. Any other failure is about the item.
fn stops_the_pass(error: &jira::JiraError) -> bool {
    matches!(error, jira::JiraError::Unauthorized { .. }) || error.is_transient()
}

/// `title` cut to the summary's longest length, on a character boundary.
fn cut_summary(title: &str) -> &str {
    match title.char_indices().nth(MAX_SUMMARY_CHARS) {
        Some((end, _)) => &title[..end],
        None => title,
    }
}

/// The SHA-256 in lowercase hex of the context Markdown written as the description; `None` for none.
fn description_hash(context: Option<&str>) -> Option<String> {
    context.map(sha256_hex)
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
