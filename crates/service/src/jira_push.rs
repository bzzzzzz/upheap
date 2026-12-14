//! The push to Jira, run by the `jira` tick job after the account check: each item that changed in a linked heap is
//! made a child issue of the heap's epic, or brought up to date (title, priority, due date, labels and a description
//! that ends in a section generated from the item), and its status is moved to the category its state maps to.
//!
//! After the item's status is moved, each of its comments that has no comment link is added to the issue.
//!
//! Before it writes the description of an issue the sync made, the push looks for an edit made in Jira: the Jira
//! text (the description as Markdown, cut before the generated section) hashes differently from the hash recorded
//! after the sync's last write, which is of what Jira returned, so Jira's own rewriting of ADF isn't an edit. If the
//! item's context is as it was at that write, the Jira text becomes the context ([`Services::apply_jira_description`])
//! and the row stays for the next tick to write the description from it, as it does while an agent's turn holds the
//! item. Otherwise the Jira text goes on the item as a comment and the description is overwritten. The poll only
//! marks the items whose Jira text changed.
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
//! pass goes on. A refusal that names only the priority, due date or labels (the project's screen lacks the field, or
//! doesn't have the priority) isn't an item's failure: the write is sent again without them, the item counts as
//! pushed, and the link's last error says what Jira won't take.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use domain::HeapId;
use domain::due::describe_due_date;
use domain::heap::Heap;
use domain::item::{Item, ItemState, Need, StateKind};
use domain::permission::Permission;
use domain::step::StepState;
use domain::user::Email;
use jiff::tz::TimeZone;
use store::StoreError;
use store::jira_comments::CommentDirection;
use store::jira_links::{DescriptionHashes, HeapLink, IssueLink};
use store::jira_outbox::{Mark, OutboxRow};

use crate::auth::sha256_hex;
use crate::comments::CopyOutcome;
use crate::items::ApplyOutcome;
use crate::jira::{JiraSettings, with_causes};
use crate::{ServiceError, Services};

/// How many outbox rows one pass reads.
const BATCH: u64 = 50;
/// How many pushes of an item may fail before it is left alone until it changes again.
const MAX_ATTEMPTS: u32 = 5;
/// How long into the job's budget a pass starts a Jira call; the rest waits for the next tick.
const CALLS_FOR: Duration = Duration::from_secs(8);
/// How long into the job's budget the poll that follows the push starts a Jira call.
pub(crate) const POLL_CALLS_FOR: Duration = Duration::from_secs(14);
/// How long into the job's budget a call that isn't a create may run: one is cut off then, and tried again on the
/// next tick, so the pass ends inside the 20 s budget. A call may take much longer than the client's 10 s timeout, as
/// the client waits out up to two rate limits of 5 s each. A create isn't cut off (see [`Pass::create_issue`]).
pub(crate) const CALLS_END: Duration = Duration::from_secs(18);
/// The longest summary Jira takes, in characters.
const MAX_SUMMARY_CHARS: usize = 255;
/// The fields a refused write is sent again without, when they are the only ones Jira names.
const SKIPPABLE_FIELDS: [&str; 3] = ["priority", "duedate", "labels"];
/// The heading of the section the sync generates at the end of a description.
const SECTION_HEADING: &str = "Synced from Upheap";
/// The last comment on the issue of an item that moved out of a linked heap into one that isn't.
const MOVED_OUT: &str = "Moved out of the synced heap in Upheap";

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
pub(crate) enum ItemError {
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
    /// A use case the push runs on the item failed, other than for the store.
    #[error("{0}")]
    Service(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<ServiceError> for ItemError {
    fn from(error: ServiceError) -> Self {
        match error {
            ServiceError::Store(error) => Self::Store(error),
            error => Self::Service(error.to_string()),
        }
    }
}

/// Whether a pass goes on after a row.
enum Flow {
    Continue,
    /// The row stays, nothing counted: no time for it.
    Stop,
}

/// What became of a row.
enum Handled {
    /// The item is in Jira as it is here, apart from what Jira refused to take, if anything.
    Pushed {
        /// What Jira refused to take, when the issue was written without it.
        skipped: Option<Skipped>,
        /// A Jira description edit that could be neither applied nor posted as a comment, for the link's last error.
        note: Option<String>,
    },
    /// Nothing is to be done for the item, and its row is gone.
    Dropped,
    /// The row stays, and no attempt is counted: the item waits for a later pass (a Jira edit of its description
    /// is held back by an agent's turn, or was just applied to the context and the next pass writes the result). The
    /// row is dated now, so it goes behind the others of its kind (ordinary or bulk).
    Waiting,
}

/// What the push found when it looked for an edit of an issue's description made in Jira.
#[derive(Clone, PartialEq, Eq)]
enum JiraEdit {
    /// No edit.
    None,
    /// The Jira text was written as the item's context; the next pass writes the description from it.
    Applied,
    /// An agent holds the item: the description isn't written, and the row stays.
    Held,
    /// The edit was kept as a comment, or noted with the given note when it couldn't be, and Jira's description is
    /// overwritten.
    Overwrite(Option<String>),
}

/// Why a Jira edit wasn't applied when the context changed in Upheap too.
const CONTEXT_CHANGED: &str = "the context changed here too";

/// What the push does about an issue's description once it has looked for an edit made in Jira.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DescriptionPlan {
    /// Write it when it differs from what was last written.
    IfChanged,
    /// Don't write it, whatever it is.
    Skip,
    /// Write it, overwriting Jira's.
    Force,
}

/// Fields Jira refused to take, which a write was sent again without.
struct Skipped {
    /// The fields, by Jira's IDs.
    fields: Vec<String>,
    /// Jira's messages about them.
    messages: Vec<String>,
}

impl Skipped {
    /// `Some` when `error` is a `400` that names fields and only among [`SKIPPABLE_FIELDS`].
    fn of(error: &jira::JiraError) -> Option<Self> {
        let errors = error.field_errors();
        let only_skippable =
            !errors.is_empty() && errors.keys().all(|field| SKIPPABLE_FIELDS.contains(&field.as_str()));
        only_skippable.then(|| Self {
            fields: errors.keys().cloned().collect(),
            messages: errors.values().cloned().collect(),
        })
    }
}

impl Skipped {
    fn names(&self, field: &str) -> bool {
        self.fields.iter().any(|name| name == field)
    }
}

/// What an item's issue should be, computed once per item and compared with what Jira has.
struct Wanted {
    summary: String,
    priority: String,
    /// `YYYY-MM-DD`, for an exact deadline.
    due_date: Option<String>,
    /// Sorted and without duplicates.
    labels: Vec<String>,
    /// The description: the context and the generated section.
    markdown: String,
    /// The hash of `markdown`.
    hash: String,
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
    /// The address every item of the heap is under in the web app, such as `https://upheap.example/h/team/heap`.
    /// Read when the pass first pushes one of the heap's rows, after it listed them, so a row a committed slug change
    /// marked is never pushed with the slugs from before that change.
    item_base: Option<String>,
    pushed: u32,
    /// Rows deleted: pushed, or nothing to push.
    handled: u32,
    errored: bool,
    /// The last "Jira won't take …" note of the pass: a field the project's screen lacks was left out of a write that
    /// then went through. A warning, not an error: [`Pass::finish`] stores it only when no item of the heap failed.
    skip_note: Option<String>,
    /// The last note of the pass about a Jira description edit that was overwritten without being kept as a comment.
    /// Shown over a skip note, being the only record of that text.
    edit_note: Option<String>,
}

/// One pass over the outbox.
pub(crate) struct Pass<'a> {
    pub(crate) services: &'a Services,
    pub(crate) settings: &'a JiraSettings,
    /// When the pass starts no more Jira calls.
    deadline: Instant,
    /// When a call that isn't a create is cut off.
    calls_end: Instant,
    /// By heap; `None` for a heap with no link.
    links: HashMap<HeapId, Option<PassLink>>,
    summary: PushSummary,
    /// Comments added to issues in this pass, for the log.
    comments_sent: AtomicU32,
}

impl Services {
    /// Pushes up to 50 items of the outbox to Jira, ordinary changes first, then the oldest change first, until 8 s
    /// after `started`, the start of the job. Does nothing when Jira isn't set up.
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
        let mut pass = Pass::new(self, settings, started + CALLS_FOR, started + CALLS_END);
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
            comments_sent = pass.comments_sent.load(Ordering::Relaxed),
            "jira push finished"
        );
        stopped.map(|()| pass.summary)
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl<'a> Pass<'a> {
    /// A pass that starts no Jira call after `deadline` and cuts a call off at `calls_end`.
    pub(crate) fn new(
        services: &'a Services,
        settings: &'a JiraSettings,
        deadline: Instant,
        calls_end: Instant,
    ) -> Self {
        Self {
            services,
            settings,
            deadline,
            calls_end,
            links: HashMap::new(),
            summary: PushSummary::default(),
            comments_sent: AtomicU32::new(0),
        }
    }
}

impl Pass<'_> {
    /// Pushes the item of `row`. An item's own failure is stored; one that is the account's or Jira's ends the pass.
    async fn push_row(&mut self, row: &OutboxRow) -> Result<Flow, PushError> {
        let item = store::items::find_item(&self.services.db, row.item_id)
            .await?
            .ok_or_else(|| StoreError::corrupt("jira_outbox", &row.item_id.to_string(), "the row has no item"))?;
        let Some(link) = self.link_of(item.heap_id).await? else {
            // The heap was unlinked, or the item moved to one that isn't.
            if let Some(from) = row.moved_out_of {
                return self.comment_moved_out(&item, from, row).await;
            }
            store::jira_outbox::delete_if_unchanged(&self.services.db, item.id, row.changed_at).await?;
            return Ok(Flow::Continue);
        };
        if !link.usable {
            self.summary.left += 1;
            return Ok(Flow::Continue);
        }
        let link = link.link.clone();
        let item_base = self.item_base_of(item.heap_id).await?;
        match self.push_item(&item, &link, &item_base, row).await {
            Ok(Handled::Pushed { skipped, note }) => {
                self.summary.pushed += 1;
                self.met(item.heap_id, |met| {
                    met.pushed += 1;
                    met.handled += 1;
                });
                if let Some(note) = note {
                    self.met(item.heap_id, |met| met.edit_note = Some(note));
                }
                if let Some(skipped) = skipped {
                    let note = format!(
                        "{}: Jira won't take {}: {}",
                        self.name_of(&item).await?,
                        skipped.fields.join(", "),
                        skipped.messages.join("; ")
                    );
                    tracing::info!(item_id = %item.id, heap_id = %item.heap_id, %note, "left fields out of a Jira write");
                    self.met(item.heap_id, |met| met.skip_note = Some(note));
                }
                Ok(Flow::Continue)
            }
            Ok(Handled::Dropped) => {
                self.met(item.heap_id, |met| met.handled += 1);
                Ok(Flow::Continue)
            }
            Ok(Handled::Waiting) => {
                // Behind the other rows of its kind, or a long hold would head every pass and could fill its batch.
                // The row exists, and a bulk mark keeps its flag. A held ordinary row still goes ahead of the bulk
                // rows: holds are few (one an agent's turn), and moving it to the bulk rows would delay its own change.
                store::jira_outbox::mark_items(&self.services.db, &[item.id], self.services.now(), Mark::Bulk).await?;
                self.summary.left += 1;
                Ok(Flow::Continue)
            }
            Err(error) => self.fail_row(&item, &link, error).await,
        }
    }

    /// What follows from `error`, an item's failed push to the issue of `link`: it is stored, and it ends the pass
    /// when it is the account's or Jira's.
    async fn fail_row(&mut self, item: &Item, link: &HeapLink, error: ItemError) -> Result<Flow, PushError> {
        match error {
            ItemError::OutOfTime | ItemError::Cancelled => Ok(Flow::Stop),
            ItemError::Store(error) => Err(error.into()),
            error => {
                let stops = matches!(&error, ItemError::Jira { error, .. } if stops_the_pass(error));
                // A `5xx` to a write counts, or a row whose write always fails would head every pass for ever.
                let counts =
                    !stops || matches!(&error, ItemError::Jira { error, write: true } if error.is_server_error());
                self.record_failure(item, link, &error, counts).await?;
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

    /// Adds the last comment to the issue of `item`, which moved out of the linked heap `from` into one that isn't
    /// linked, and drops the row. With the old heap unlinked since, or no issue, there is nothing to say.
    async fn comment_moved_out(&mut self, item: &Item, from: HeapId, row: &OutboxRow) -> Result<Flow, PushError> {
        let issue = store::jira_links::find_issue_link(&self.services.db, item.id).await?;
        let from_link = self.link_of(from).await?.map(|met| met.link.clone());
        if let (Some(issue), Some(link)) = (issue, from_link) {
            let client = &self.settings.client;
            let sent = async {
                self.in_time()?;
                self.write(client.add_comment(&issue.issue_id, jira::markdown_to_adf(MOVED_OUT)))
                    .await
            }
            .await;
            if let Err(error) = sent {
                return self.fail_row(item, &link, error).await;
            }
        }
        store::jira_outbox::delete_if_unchanged(&self.services.db, item.id, row.changed_at).await?;
        Ok(Flow::Continue)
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
        let message = format!("{}: {error}", self.name_of(item).await?);
        tracing::warn!(item_id = %item.id, heap_id = %item.heap_id, %message, "can't push an item to Jira");
        if counts {
            store::jira_outbox::record_attempt(db, item.id).await?;
        }
        store::jira_links::record_link_error(db, link.heap_id, &message).await?;
        self.met(link.heap_id, |met| met.errored = true);
        Ok(())
    }

    /// How a message about `item` names it: its issue's key, or its own key before it has an issue.
    async fn name_of(&self, item: &Item) -> Result<String, StoreError> {
        Ok(
            match store::jira_links::find_issue_link(&self.services.db, item.id).await? {
                Some(issue) => issue.issue_key,
                None => item.key.to_string(),
            },
        )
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
                item_base: None,
                pushed: 0,
                handled: 0,
                errored: !usable,
                skip_note: None,
                edit_note: None,
            }),
        );
        Ok(())
    }

    /// The address the items of `heap_id`, a heap met in this pass, are under in the web app, read the first time
    /// the pass asks.
    async fn item_base_of(&mut self, heap_id: HeapId) -> Result<String, StoreError> {
        let read = self.links.get(&heap_id).and_then(|met| met.as_ref()?.item_base.clone());
        if let Some(base) = read {
            return Ok(base);
        }
        let base = self.item_base(heap_id).await?;
        self.met(heap_id, |met| met.item_base = Some(base.clone()));
        Ok(base)
    }

    /// The address the heap's items are under in the web app, built like the short link the CLI gives to a document.
    async fn item_base(&self, heap_id: HeapId) -> Result<String, StoreError> {
        let db = &self.services.db;
        let heap = store::heaps::find_heap(db, heap_id)
            .await?
            .ok_or_else(|| StoreError::corrupt("jira_heap_links", &heap_id.to_string(), "the link has no heap"))?;
        let team = store::teams::find_team(db, heap.team_id)
            .await?
            .ok_or_else(|| StoreError::corrupt("heaps", &heap_id.to_string(), "the heap's team is missing"))?;
        Ok(format!(
            "{}/h/{}/{}",
            self.services.base_url().trim_end_matches('/'),
            team.slug,
            heap.slug
        ))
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
    pub(crate) async fn owner_has_access(&self, link: &HeapLink) -> Result<bool, StoreError> {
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
    pub(crate) async fn read<T>(&self, call: impl Future<Output = Result<T, jira::JiraError>>) -> Result<T, ItemError> {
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
    pub(crate) fn in_time(&self) -> Result<(), ItemError> {
        if Instant::now() >= self.deadline {
            return Err(ItemError::OutOfTime);
        }
        Ok(())
    }

    /// What the item's issue should be, from the item, its tags and steps and the link's priority map and time zone.
    async fn wanted(&self, item: &Item, link: &HeapLink, item_base: &str) -> Result<Wanted, StoreError> {
        let db = &self.services.db;
        // The name was checked when the link was stored, so one that doesn't resolve is a corrupt row.
        let tz = match link.time_zone.as_deref() {
            Some(name) => TimeZone::get(name).map_err(|error| {
                StoreError::corrupt(
                    "jira_heap_links",
                    &link.heap_id.to_string(),
                    format!("time_zone {name:?}: {error}"),
                )
            })?,
            None => TimeZone::UTC,
        };
        let priority = link
            .priority_map
            .get(&item.need)
            .map_or_else(|| default_priority(item.need), String::as_str)
            .to_owned();
        let due_date = item
            .due
            .filter(|due| due.firm)
            .map(|due| due.at.to_jiff().to_zoned(tz.clone()).date().to_string());
        let labels: BTreeSet<String> = store::tags::list_tags_in_heap(db, item.heap_id, &item.tags)
            .await?
            .iter()
            .map(|tag| tag.name.as_str().split_whitespace().collect::<Vec<_>>().join("-"))
            .collect();
        let steps = store::steps::list_steps(db, item.id).await?;
        let markdown = markdown(item, &steps, &tz, &format!("{item_base}/{}", item.key));
        Ok(Wanted {
            summary: cut_summary(item.title.as_str()).to_owned(),
            priority,
            due_date,
            labels: labels.into_iter().collect(),
            hash: sha256_hex(&markdown),
            markdown,
        })
    }

    /// Brings the item's issue up to date, making it first if it has none, and deletes the row.
    async fn push_item(
        &self,
        item: &Item,
        link: &HeapLink,
        item_base: &str,
        row: &OutboxRow,
    ) -> Result<Handled, ItemError> {
        let db = &self.services.db;
        let client = &self.settings.client;
        let mut held = false;
        let mut note = None;
        let (issue_id, current, skipped) = match store::jira_links::find_issue_link(db, item.id).await? {
            None if item.is_closed() => {
                store::jira_outbox::delete_if_unchanged(db, item.id, row.changed_at).await?;
                return Ok(Handled::Dropped);
            }
            None => {
                self.in_time()?;
                let wanted = self.wanted(item, link, item_base).await?;
                let (created, skipped) = self.create_issue(item, link, wanted).await?;
                self.in_time()?;
                let issue = self.read(client.load_issue(&created, "status,description")).await?;
                store::jira_links::set_text_hashes(
                    db,
                    item.id,
                    &sha256_hex(&jira_text(issue.fields.description.as_ref())),
                    &context_hash(item),
                    self.services.now(),
                )
                .await?;
                (created, issue.fields.status, skipped)
            }
            Some(issue_link) => {
                self.in_time()?;
                let issue = match self
                    .read(client.load_issue(
                        &issue_link.issue_id,
                        "summary,status,parent,priority,duedate,labels,description",
                    ))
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
                let check = self.check_jira_edit(item, link, &issue_link, &issue).await?;
                let plan = match check {
                    JiraEdit::Applied => return Ok(Handled::Waiting),
                    JiraEdit::None => DescriptionPlan::IfChanged,
                    JiraEdit::Held => {
                        held = true;
                        DescriptionPlan::Skip
                    }
                    JiraEdit::Overwrite(edit_note) => {
                        note = edit_note;
                        DescriptionPlan::Force
                    }
                };
                let wanted = self.wanted(item, link, item_base).await?;
                let skipped = self.edit_issue(item, link, &issue_link, &issue, &wanted, plan).await?;
                (issue_link.issue_id, issue.fields.status, skipped)
            }
        };
        self.move_status(item, &issue_id, current).await?;
        self.push_comments(item, &issue_id).await?;
        if held {
            return Ok(Handled::Waiting);
        }
        store::jira_outbox::delete_if_unchanged(db, item.id, row.changed_at).await?;
        Ok(Handled::Pushed { skipped, note })
    }

    /// Looks for a description edited in Jira since the sync wrote it: the Jira text of `issue` hashes differently from
    /// the one recorded. When the context is as it was at that write, the Jira text becomes the context
    /// ([`JiraEdit::Applied`]), or waits while an agent holds the item ([`JiraEdit::Held`]). When the context changed
    /// here too, or Jira's text can't become the context, it goes on the item as a comment and Jira's description is
    /// overwritten ([`JiraEdit::Overwrite`]), or waits as above when the comment can't be written yet.
    async fn check_jira_edit(
        &self,
        item: &Item,
        link: &HeapLink,
        issue_link: &IssueLink,
        issue: &jira::Issue,
    ) -> Result<JiraEdit, ItemError> {
        let text = jira_text(issue.fields.description.as_ref());
        let text_hash = sha256_hex(&text);
        if issue_link
            .jira_text_hash
            .as_deref()
            .is_none_or(|hash| hash == text_hash)
        {
            return Ok(JiraEdit::None);
        }
        let services = self.services;
        let context = item.description.as_ref().map_or("", |context| context.as_str()).trim();
        // Jira's text of a write may differ from the Markdown sent (`* ` lists come back as `- `), so the context is
        // compared as it would come back too.
        if text == context || text == jira_text(Some(&jira::markdown_to_adf(context))) {
            // The sync's own write whose answer was lost, or an edit to what the context already says: nothing to
            // apply. The next write records the hashes from Jira's answer.
            let db = &services.db;
            store::jira_links::set_text_hashes(db, item.id, &text_hash, &context_hash(item), services.now()).await?;
            return Ok(JiraEdit::None);
        }
        let reason = if issue_link.context_hash.as_deref() == Some(context_hash(item).as_str()) {
            let outcome = services
                .apply_jira_description(
                    link.linked_by,
                    item.id,
                    issue_link.context_hash.as_deref().unwrap_or_default(),
                    &text,
                    &text_hash,
                )
                .await?;
            match outcome {
                ApplyOutcome::Applied => return Ok(JiraEdit::Applied),
                ApplyOutcome::Held => return Ok(JiraEdit::Held),
                ApplyOutcome::ContextChanged => CONTEXT_CHANGED.to_owned(),
                ApplyOutcome::Rejected(why) => why,
            }
        } else {
            CONTEXT_CHANGED.to_owned()
        };
        let db = &services.db;
        let outcome = services
            .post_jira_description_conflict(link.linked_by, item.id, &issue_link.issue_key, &reason, &text)
            .await?;
        let note = match outcome {
            CopyOutcome::Copied => None,
            CopyOutcome::Held => return Ok(JiraEdit::Held),
            CopyOutcome::Full => {
                Some("the item has the most comments it can take; a Jira description edit wasn't posted".to_owned())
            }
            CopyOutcome::Rejected(why) => Some(format!("can't post a Jira description edit: {why}")),
        };
        let note = note.map(|note| format!("{}: {note}", issue_link.issue_key));
        if let Some(note) = &note {
            // Stored now too, in case the pass doesn't get as far as its end.
            store::jira_links::record_link_error(db, link.heap_id, note).await?;
        }
        // So a later failed write doesn't post the comment again, and is still retried.
        store::jira_links::set_jira_edit_seen(db, item.id, &text_hash, services.now()).await?;
        Ok(JiraEdit::Overwrite(note))
    }

    /// Makes the item's issue and stores that it became it; returns the issue's ID, and what Jira refused to take if
    /// the issue was made without it.
    ///
    /// The steps run in a task of their own that this future only awaits. If the future is dropped between them
    /// (the job's timeout, or a caller that went away), the task still stores the link, so the next pass finds the
    /// issue and edits it instead of making a second one. The task may outlive the job's budget, though: the client
    /// waits out up to two rate limits, so a create started just before the pass's deadline can take about 40 s, and
    /// a refusal of the priority, due date or labels sends it once more. The job therefore keeps its lease when it
    /// runs over, which ends 60 s after the budget, so no other run starts a create for the same item meanwhile. A
    /// failure of the store itself, with the issue made, is the one case left that makes a duplicate; the database
    /// being down at that moment is what it takes.
    async fn create_issue(
        &self,
        item: &Item,
        link: &HeapLink,
        wanted: Wanted,
    ) -> Result<(String, Option<Skipped>), ItemError> {
        let client = Arc::clone(&self.settings.client);
        let db = self.services.db.clone();
        let now = self.services.now();
        let (item_id, project_id, issue_type, epic_id) = (
            item.id,
            link.project_id.clone(),
            link.issue_type.clone(),
            link.epic_id.clone(),
        );
        tokio::spawn(async move {
            let new_issue = jira::NewIssue {
                project_id: &project_id,
                issue_type: &issue_type,
                parent_id: &epic_id,
                summary: &wanted.summary,
                description: Some(jira::markdown_to_adf(&wanted.markdown)),
                priority: Some(&wanted.priority),
                due_date: wanted.due_date.clone(),
                labels: (!wanted.labels.is_empty()).then(|| wanted.labels.clone()),
            };
            let (created, skipped) = match client.create_issue(&new_issue).await {
                Ok(created) => (created, None),
                Err(error) => {
                    let Some(skipped) = Skipped::of(&error) else {
                        return Err(ItemError::Jira { error, write: true });
                    };
                    let without = jira::NewIssue {
                        priority: new_issue.priority.filter(|_| !skipped.names("priority")),
                        due_date: new_issue.due_date.clone().filter(|_| !skipped.names("duedate")),
                        labels: new_issue.labels.clone().filter(|_| !skipped.names("labels")),
                        ..new_issue
                    };
                    let created = client
                        .create_issue(&without)
                        .await
                        .map_err(|error| ItemError::Jira { error, write: true })?;
                    (created, Some(skipped))
                }
            };
            let issue_link = IssueLink {
                issue_id: created.id.clone(),
                issue_key: created.key,
                description_hash: Some(wanted.hash),
                jira_text_hash: None,
                context_hash: None,
            };
            store::jira_links::insert_issue_link(&db, item_id, &issue_link, now).await?;
            Ok::<_, ItemError>((created.id, skipped))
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

    /// Writes what differs between `wanted` and `issue`: the summary, the priority, the due date, the labels (as a
    /// set), the description (by the hash of the Markdown last written), and the parent when the heap was linked to
    /// another epic. When Jira refuses only the priority, due date or labels, writes the rest and says what it
    /// refused.
    async fn edit_issue(
        &self,
        item: &Item,
        link: &HeapLink,
        issue_link: &IssueLink,
        issue: &jira::Issue,
        wanted: &Wanted,
        plan: DescriptionPlan,
    ) -> Result<Option<Skipped>, ItemError> {
        let description_changed = match plan {
            DescriptionPlan::IfChanged => issue_link.description_hash.as_deref() != Some(wanted.hash.as_str()),
            DescriptionPlan::Skip => false,
            DescriptionPlan::Force => true,
        };
        let have_labels: BTreeSet<&str> = issue.fields.labels.iter().flatten().map(String::as_str).collect();
        let want_labels: BTreeSet<&str> = wanted.labels.iter().map(String::as_str).collect();
        let edit = jira::IssueEdit {
            summary: (issue.fields.summary.as_deref() != Some(wanted.summary.as_str()))
                .then_some(wanted.summary.as_str()),
            description: description_changed.then(|| jira::markdown_to_adf(&wanted.markdown)),
            parent_id: (issue.fields.parent.as_ref().map(|parent| parent.id.as_str()) != Some(link.epic_id.as_str()))
                .then_some(link.epic_id.as_str()),
            priority: (issue.fields.priority.as_ref().map(|priority| priority.name.as_str())
                != Some(wanted.priority.as_str()))
            .then_some(wanted.priority.as_str()),
            due_date: (issue.fields.duedate != wanted.due_date).then(|| wanted.due_date.clone()),
            labels: (have_labels != want_labels).then(|| wanted.labels.clone()),
        };
        if edit.is_empty() {
            return Ok(None);
        }
        self.in_time()?;
        // The issue as Jira stored the description, when this edit wrote it.
        let mut written = None;
        let skipped = match self.write(self.settings.client.edit_issue(&issue.id, &edit)).await {
            Ok(answer) => {
                written = answer;
                None
            }
            Err(error) => {
                let refused = match &error {
                    ItemError::Jira { error, .. } => Skipped::of(error),
                    _ => None,
                };
                let Some(refused) = refused else {
                    return Err(error);
                };
                let without = jira::IssueEdit {
                    priority: edit.priority.filter(|_| !refused.names("priority")),
                    due_date: edit.due_date.clone().filter(|_| !refused.names("duedate")),
                    labels: edit.labels.clone().filter(|_| !refused.names("labels")),
                    ..edit
                };
                if !without.is_empty() {
                    self.in_time()?;
                    written = self.write(self.settings.client.edit_issue(&issue.id, &without)).await?;
                }
                Some(refused)
            }
        };
        if description_changed {
            // No description in the answer turns detection off until the next write.
            let jira_text_hash = written
                .as_ref()
                .and_then(|issue| issue.fields.description.as_ref())
                .map(|description| sha256_hex(&jira_text(Some(description))));
            let hashes = DescriptionHashes {
                description: &wanted.hash,
                jira_text: jira_text_hash.as_deref(),
                context: &context_hash(item),
            };
            store::jira_links::set_description_hashes(&self.services.db, item.id, hashes, self.services.now()).await?;
        }
        Ok(skipped)
    }

    /// Adds each comment of the item that has no comment link to the issue, in comment-number order, and links it.
    /// That is every comment, written before the heap was linked or not, and not one that came from Jira. The
    /// comment reads "**From Upheap, <author>**", then its text; the author is the person's display name, or
    /// "<name>'s agent" for a comment written in a run.
    ///
    /// An add whose answer is lost (a timeout, a call cut off at the end of the pass) may have been made in Jira
    /// without its link being stored, so the comment is sent again by the next pass: a rare duplicate, the same as a
    /// lost answer to a create. Nothing is built for it.
    async fn push_comments(&self, item: &Item, issue_id: &str) -> Result<(), ItemError> {
        let db = &self.services.db;
        let comments = store::comments::list_comments(db, item.id).await?;
        let ids: Vec<_> = comments.iter().map(|comment| comment.id).collect();
        let linked = store::jira_comments::list_linked_comments(db, &ids).await?;
        for comment in comments.iter().filter(|comment| !linked.contains(&comment.id)) {
            let author = store::users::find_user(db, comment.created_by).await?.ok_or_else(|| {
                StoreError::corrupt("item_comments", &comment.id.to_string(), "the comment has no author")
            })?;
            let name = author.display_name.as_str();
            let from = if comment.run_id.is_some() {
                format!("{name}'s agent")
            } else {
                name.to_owned()
            };
            let markdown = comment_markdown(&from, comment.body.as_str());
            self.in_time()?;
            let created = self
                .write(
                    self.settings
                        .client
                        .add_comment(issue_id, jira::markdown_to_adf(&markdown)),
                )
                .await?;
            store::jira_comments::insert_comment_link(
                db,
                comment.id,
                &created.id,
                CommentDirection::ToJira,
                self.services.now(),
            )
            .await?;
            self.comments_sent.fetch_add(1, Ordering::Relaxed);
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

    /// For each link that fared well in this pass: records the pass when an item was pushed. When no row of the heap
    /// is left with failed attempts, stores the pass's edit note, or else its skip note, as the link's last error, or
    /// else clears a stale error when something was pushed or dropped. A row that failed keeps its error showing over
    /// a note.
    async fn finish(&self) -> Result<(), StoreError> {
        let db = &self.services.db;
        for met in self.links.values().flatten().filter(|met| !met.errored) {
            if met.pushed > 0 {
                store::jira_links::record_link_pass(db, met.link.heap_id, self.services.now()).await?;
            }
            if met.handled == 0 || store::jira_outbox::has_failing_rows_in_heap(db, met.link.heap_id).await? {
                continue;
            }
            match met.edit_note.as_ref().or(met.skip_note.as_ref()) {
                Some(note) => store::jira_links::record_link_error(db, met.link.heap_id, note).await?,
                None => store::jira_links::clear_link_error(db, met.link.heap_id).await?,
            }
        }
        Ok(())
    }
}

/// Whether `error` would be met again by the next item: the account is refused, or Jira is rate limiting, can't be
/// reached or is failing. Any other failure is about the item.
pub(crate) fn stops_the_pass(error: &jira::JiraError) -> bool {
    matches!(error, jira::JiraError::Unauthorized { .. }) || error.is_transient()
}

/// `title` cut to the summary's longest length, on a character boundary.
fn cut_summary(title: &str) -> &str {
    match title.char_indices().nth(MAX_SUMMARY_CHARS) {
        Some((end, _)) => &title[..end],
        None => title,
    }
}

/// The Jira priority an item's need maps to when the link's priority map doesn't name one.
const fn default_priority(need: Need) -> &'static str {
    match need {
        Need::Idea => "Lowest",
        Need::NiceToHave => "Low",
        Need::Expected => "Medium",
        Need::Critical => "Highest",
    }
}

/// The hash of the item's context, the empty string when it has none.
pub(crate) fn context_hash(item: &Item) -> String {
    sha256_hex(item.description.as_ref().map_or("", |context| context.as_str()))
}

/// The Jira text of an issue: its description as Markdown without the generated section, trimmed. Empty for none.
pub(crate) fn jira_text(description: Option<&serde_json::Value>) -> String {
    let markdown = description.map(jira::adf_to_markdown).unwrap_or_default();
    cut_section(&markdown).trim().to_owned()
}

/// `markdown` up to the generated section: its last rule followed by a blank line and the section's heading line.
/// The whole text when it has none.
fn cut_section(markdown: &str) -> &str {
    let marker = format!("---\n\n## {SECTION_HEADING}");
    for (start, _) in markdown.rmatch_indices(&marker) {
        let after = &markdown[start + marker.len()..];
        if (start == 0 || markdown[..start].ends_with('\n')) && (after.is_empty() || after.starts_with('\n')) {
            return &markdown[..start];
        }
    }
    markdown
}

/// The description to write: the item's context, then a rule and a section generated from the item, ending in the
/// link `url` back to it. A line of the section is left out when the item has nothing for it.
fn markdown(item: &Item, steps: &[domain::step::Step], tz: &TimeZone, url: &str) -> String {
    let mut lines = Vec::new();
    if let Some(effort) = item.effort {
        lines.push(format!("- Effort: {}", effort.label()));
    }
    if let Some(impact) = item.impact {
        lines.push(format!("- Impact: {}", impact.label()));
    }
    if let Some(due) = item.due.filter(|due| !due.firm) {
        lines.push(format!("- Due: {}", describe_due_date(due, tz)));
    }
    if let ItemState::Blocked {
        reason: Some(reason), ..
    } = &item.state
    {
        lines.push(format!("- Blocked: {}", plain(reason.as_str())));
    }
    if !steps.is_empty() {
        lines.push("- Steps:".to_owned());
        // In their order: `store::steps::list_steps` reads them by position.
        for step in steps {
            let title = plain(step.title.as_str());
            lines.push(match step.state {
                StepState::Ticked => format!("  - \u{2611} {title}"),
                StepState::Open => format!("  - \u{2610} {title}"),
                StepState::Dropped => format!("  - ~~{title}~~"),
            });
        }
    }
    let mut markdown = String::new();
    if let Some(context) = &item.description {
        markdown.push_str(context.as_str());
        markdown.push_str("\n\n");
    }
    markdown.push_str(&format!("---\n\n## {SECTION_HEADING}\n\n"));
    if !lines.is_empty() {
        markdown.push_str(&lines.join("\n"));
        markdown.push_str("\n\n");
    }
    markdown.push_str(&format!("[Open in Upheap]({url})"));
    markdown
}

/// A comment as it goes to Jira: a bold line naming its author, then its text. The text stays Markdown; the author's
/// name comes from another user, so it shows as written (`plain`).
fn comment_markdown(from: &str, body: &str) -> String {
    format!("**From Upheap, {}**\n\n{body}", plain(from))
}

/// `text` as Markdown that reads as exactly that text in Jira. CommonMark reads a backslash before any ASCII
/// punctuation character as that character, so every one is escaped, and each line break becomes a space, so no line
/// starts a block of its own (Markdown shows a single break as a space anyway).
fn plain(text: &str) -> String {
    let mut markdown = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            '\r' | '\n' if markdown.ends_with([' ', '\t']) => {}
            '\r' | '\n' => markdown.push(' '),
            c if c.is_ascii_punctuation() => {
                markdown.push('\\');
                markdown.push(c);
            }
            c => markdown.push(c),
        }
    }
    markdown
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

    #[test]
    fn the_section_is_cut_off_the_jira_text() {
        let section = format!("---\n\n## {SECTION_HEADING}\n\n- Effort: S\n\n[Open in Upheap](https://x/h/t/h/K-1)");

        assert_eq!(cut_section(&format!("Context\n\n{section}")).trim(), "Context");
        assert_eq!(cut_section(&section), "");
        assert_eq!(cut_section("Context only"), "Context only");
        // A rule in the context itself, not followed by the heading, stays.
        let context = "Above\n\n---\n\nBelow";
        assert_eq!(cut_section(&format!("{context}\n\n{section}")).trim(), context);
        assert_eq!(cut_section(context), context);
        // The last section wins, and a heading line that only starts with the section's isn't it.
        let twice = format!("A\n\n{section}\n\nB\n\n{section}");
        assert_eq!(cut_section(&twice).trim(), format!("A\n\n{section}\n\nB"));
        assert_eq!(
            cut_section("A\n\n---\n\n## Synced from Upheap too"),
            "A\n\n---\n\n## Synced from Upheap too"
        );
    }

    #[test]
    fn step_titles_and_the_blocked_reason_show_as_written() {
        let title = |raw: &str| domain::item::Title::parse(raw).expect("valid");
        let mut item = Item::new(
            domain::ItemId::from_uuid(uuid::Uuid::nil()),
            HeapId::from_uuid(uuid::Uuid::nil()),
            domain::handle::ItemKey::parse("k3x9a").expect("valid"),
            domain::item::NewItem {
                kind: domain::item::Kind::Task,
                title: title("Item"),
                description: None,
                need: Need::Expected,
                effort: None,
                impact: None,
                due: None,
                arrives_at: None,
                tags: BTreeSet::new(),
                parameters: std::collections::BTreeMap::new(),
                origin: None,
                blocked_by: None,
            },
            domain::UserId::from_uuid(uuid::Uuid::nil()),
            domain::Timestamp::EPOCH,
        );
        item.state = ItemState::Blocked {
            by: None,
            reason: Some(domain::item::BlockReason::parse("*legal* signs [it](https://x)\n---").expect("valid")),
        };
        let titles = [
            ("*draft*", StepState::Ticked),
            ("[x](y)", StepState::Open),
            ("~~a~~", StepState::Dropped),
            ("# h", StepState::Open),
            ("1. x", StepState::Open),
            ("<b>b</b> &amp; `c` \\ _d_ !", StepState::Open),
            ("line one\n- line two", StepState::Open),
        ];
        let steps: Vec<_> = titles
            .iter()
            .zip(1..)
            .map(|((raw, state), n)| domain::step::Step {
                id: domain::StepId::from_uuid(uuid::Uuid::from_u128(n.into())),
                item_id: item.id,
                number: domain::step::StepNumber::new(n).expect("positive"),
                position: n,
                title: title(raw),
                context: None,
                state: *state,
                origin_id: None,
                created_by: None,
                run_id: None,
                edited_by: None,
                edited_run_id: None,
                created_at: domain::Timestamp::EPOCH,
                version: domain::Version::INITIAL,
            })
            .collect();

        let adf = jira::markdown_to_adf(&markdown(&item, &steps, &TimeZone::UTC, "https://x/i/k3x9a"));

        // Each list item's text, with the marks on it.
        fn list_items(node: &serde_json::Value, found: &mut Vec<(String, BTreeSet<String>)>) {
            if node["type"] == "listItem" {
                let mut text = String::new();
                let mut marks = BTreeSet::new();
                for inline in node["content"][0]["content"].as_array().into_iter().flatten() {
                    text.push_str(inline["text"].as_str().unwrap_or_default());
                    for mark in inline["marks"].as_array().into_iter().flatten() {
                        marks.insert(mark["type"].as_str().unwrap_or_default().to_owned());
                    }
                }
                found.push((text, marks));
            }
            for child in node["content"].as_array().into_iter().flatten() {
                list_items(child, found);
            }
        }
        let mut found = Vec::new();
        list_items(&adf, &mut found);
        let plain = |text: &str| (text.to_owned(), BTreeSet::new());
        assert_eq!(
            found,
            [
                plain("Blocked: *legal* signs [it](https://x) ---"),
                plain("Steps:"),
                plain("\u{2611} *draft*"),
                plain("\u{2610} [x](y)"),
                ("~~a~~".to_owned(), BTreeSet::from(["strike".to_owned()])),
                plain("\u{2610} # h"),
                plain("\u{2610} 1. x"),
                plain("\u{2610} <b>b</b> &amp; `c` \\ _d_ !"),
                plain("\u{2610} line one - line two"),
            ]
        );
    }

    #[test]
    fn the_comment_author_shows_as_written() {
        for name in ["Ann **x", "[Bob](https://evil)'s agent", "_Cid_ `d` <e>"] {
            let adf = jira::markdown_to_adf(&comment_markdown(name, "the *body* stays"));

            // The header's text, all of it bold and nothing else.
            let header = adf["content"][0]["content"].as_array().cloned().unwrap_or_default();
            let text: String = header
                .iter()
                .map(|node| node["text"].as_str().unwrap_or_default())
                .collect();
            assert_eq!(text, format!("From Upheap, {name}"));
            for node in &header {
                assert_eq!(node["marks"], serde_json::json!([{"type": "strong"}]), "{node}");
            }
            assert_eq!(
                adf["content"][1]["content"][1]["marks"],
                serde_json::json!([{"type": "em"}])
            );
        }
    }
}
