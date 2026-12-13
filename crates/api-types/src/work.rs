//! The agent's queue and its runs: what to work on next, claiming it, and how a run ends.
//!
//! The first item of the queue is `WorkItemDto`. Claiming it starts a run (`RunDto`), which an agent uses with the
//! `Upheap-Run` header until it reaches the turn's goal or finishes. Conversions from the service layer's views are in
//! `api`.

use domain::run::RunEnd;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::comments::CommentDto;
use crate::common::{ItemRefDto, KindDto, StageDto, StateDto};
use crate::turns::{GoalDto, ReachDto};
use crate::waiting::ItemHeapDto;

/// An item an agent may work on: the item, its heap, and the turn it works to.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = WorkItem)]
pub struct WorkItemDto {
    pub id: Uuid,
    /// Five characters, unique within the heap.
    #[schema(example = "k3x9a")]
    pub key: String,
    pub title: String,
    pub kind: KindDto,
    /// Where the item is now.
    pub stage: StageDto,
    pub heap: ItemHeapDto,
    /// The stable state the turn goes to.
    pub goal: GoalDto,
    pub reach: ReachDto,
    /// What the person told the agent: plain text; `null` when they said nothing.
    pub line: Option<String>,
    /// How many runs the turn has had, ended or not. Whether the work was started is `started`.
    pub runs: u32,
    /// Whether a run has already worked on this send of the item: its open turn, or an earlier stage of the same
    /// all-the-way send or the note it was split from. Such an item gets the queue's started-work boost.
    pub started: bool,
    /// How many of the turn's runs in a row failed. At 3 the turn is stuck and not in the queue.
    pub failed_runs: u32,
}

/// The first item of the queue, if there is one.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = WorkNext)]
pub struct WorkNextDto {
    /// `null` when nothing in the given heaps waits for an agent.
    pub item: Option<WorkItemDto>,
    /// How many items in the given heaps wait for the person: with an open question, a stuck turn or a gone blocker,
    /// and not held by someone else. An item counts once.
    pub waiting_count: u32,
    /// How many items wait for the person in each given heap that has any, in the queue's heap order; they add up to
    /// `waiting_count`.
    #[serde(default)]
    pub waiting: Vec<WaitingInHeapDto>,
}

/// The whole queue, in the order `GET /work/next` and a claim take it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = WorkQueue)]
pub struct WorkQueueDto {
    /// Every item in the given heaps that waits for an agent, the one a claim takes first.
    pub items: Vec<QueuedItemDto>,
    /// How many items in the given heaps wait for the person: with an open question, a stuck turn or a gone blocker,
    /// and not held by someone else. An item counts once.
    pub waiting_count: u32,
    /// How many items wait for the person in each given heap that has any, in the queue's heap order; they add up to
    /// `waiting_count`.
    #[serde(default)]
    pub waiting: Vec<WaitingInHeapDto>,
}

/// An item of the queue, with why it stands where it does.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = QueuedItem)]
pub struct QueuedItemDto {
    pub item: WorkItemDto,
    /// `in_progress` or `open`: the group of the heap's list that `heap_position` counts in, as the list pins items
    /// in progress above the open ones.
    pub state: StateDto,
    /// The item's 1-based position in its heap's list as the person sees it by default, within its group.
    pub heap_position: u32,
    /// The caller's priority for the item's heap, 1 to 10.
    pub heap_priority: u8,
    /// Whether the turn's latest run ended as `limited`, cut off by the agent tool's usage limit. Such items come
    /// before all others, so the work a limit cut off goes on first once it resets.
    pub limited: bool,
}

/// The items waiting for the person in one heap.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = WaitingInHeap)]
pub struct WaitingInHeapDto {
    pub heap: ItemHeapDto,
    /// At least 1.
    pub count: u32,
}

/// How a run ended.
///
/// - `reached`: it said the turn's goal was reached, and the check passed.
/// - `asked`: it asked one or more questions, so the person has the item.
/// - `failed`: it ended without either, or nobody heard from it for 30 minutes.
/// - `taken_back`: the person took the turn back while the run was live. Not a failure.
/// - `handed_back`: it found nothing to do and handed the turn back. Not a failure.
/// - `limited`: the run stopped because the account hit the agent tool's usage limit. Not a failure.
/// - `watching`: the run waits on its own pull request, which is its one link; the turn stays open with a watch. Not a
///   failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = RunEnd)]
pub enum RunEndDto {
    Reached,
    Asked,
    Failed,
    TakenBack,
    /// The run found nothing to do and handed the turn back. Not a failure.
    HandedBack,
    /// The run stopped because the account hit the agent tool's usage limit. Not a failure.
    Limited,
    /// The run waits on its own pull request, and the turn stays open with a watch. Not a failure.
    Watching,
    /// An end this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<RunEnd> for RunEndDto {
    fn from(end: RunEnd) -> Self {
        match end {
            RunEnd::Reached => Self::Reached,
            RunEnd::Asked => Self::Asked,
            RunEnd::Failed => Self::Failed,
            RunEnd::TakenBack => Self::TakenBack,
            RunEnd::HandedBack => Self::HandedBack,
            RunEnd::Limited => Self::Limited,
            RunEnd::Watching => Self::Watching,
        }
    }
}

/// A run: one go an agent has at an item's turn.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Run)]
pub struct RunDto {
    pub id: Uuid,
    /// The item the run holds.
    pub item: WorkItemDto,
    /// UTC milliseconds.
    pub started_at: i64,
    /// UTC milliseconds. When the run was last heard from: a heartbeat or a write made in it. After 30 minutes without
    /// either, the run lapses.
    pub heard_at: i64,
    /// The item's stage when the run started.
    pub from_stage: StageDto,
    /// UTC milliseconds; `null` while the run has not ended.
    pub ended_at: Option<i64>,
    /// `null` while the run has not ended.
    pub end: Option<RunEndDto>,
    /// What the run said it reached, or why it handed the turn back; `null` unless it ended as `reached` or
    /// `handed_back`.
    pub result: Option<String>,
    pub links: Vec<String>,
    /// Why the run failed; `null` unless it ended as `failed`.
    pub failure: Option<String>,
    /// What the run cost in US dollars; `null` until `finish` sets it.
    pub cost_usd: Option<f64>,
    /// The run's review; `null` until one starts. A run ended, and a short second pass may then add items linked to
    /// it: within an hour of the run's end, once.
    pub review: Option<RunReviewDto>,
}

/// A review of a run that ended.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = RunReview)]
pub struct RunReviewDto {
    /// UTC milliseconds. Items may be added in the run's name for 30 minutes after this, until the review finishes.
    pub started_at: i64,
    /// UTC milliseconds; `null` until the review finishes.
    pub ended_at: Option<i64>,
    /// What the review cost in US dollars; `null` when none was recorded.
    pub cost_usd: Option<f64>,
    /// The model it used; `null` when none was recorded.
    pub model: Option<String>,
    /// Why the review failed; `null` when it didn't.
    pub failure: Option<String>,
    /// Up to 3 `https` addresses the review left.
    pub links: Vec<String>,
}

/// A run as an item's page lists it: when it ran, how it ended and what it cost.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemRun)]
pub struct ItemRunDto {
    pub id: Uuid,
    /// UTC milliseconds: when the run was claimed.
    pub started_at: i64,
    /// UTC milliseconds; `null` while the run has not ended.
    pub ended_at: Option<i64>,
    /// UTC milliseconds: when the run's agent tool started, as the loop reported it. `null` when not recorded: a run
    /// made before this was kept, or whose tool never started.
    pub tool_started_at: Option<i64>,
    /// UTC milliseconds: when the run's agent tool exited. `null` when not recorded.
    pub tool_ended_at: Option<i64>,
    /// The agent tool that ran it (`claude`, `copilot`). `null` when not recorded.
    pub tool: Option<String>,
    /// The model it used. `null` when not recorded.
    pub model: Option<String>,
    /// When the run started, ready to show: the time ("14:02") if it was today, else the date ("yesterday", "3 Nov"),
    /// in the request's timezone.
    pub started_label: String,
    /// The item's stage when the run started.
    pub from_stage: StageDto,
    /// Where the run was going: the goal of its turn.
    pub goal: GoalDto,
    /// `null` while the run has not ended.
    pub end: Option<RunEndDto>,
    /// What the run said it reached, or why it handed the turn back; `null` unless it ended as `reached` or
    /// `handed_back`.
    pub result: Option<String>,
    pub links: Vec<String>,
    /// Why the run failed; `null` unless it ended as `failed`.
    pub failure: Option<String>,
    /// What the run cost in US dollars; `null` when it wasn't reported.
    pub cost_usd: Option<f64>,
    /// The run's review; `null` when it has none.
    pub review: Option<RunReviewDto>,
}

/// A claim: the run started on the first item of the queue.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Claim)]
pub struct ClaimDto {
    /// `null` when nothing in the given heaps waits for an agent.
    pub run: Option<RunDto>,
    /// As in `WorkNext`.
    pub waiting_count: u32,
    /// As in `WorkNext`.
    #[serde(default)]
    pub waiting: Vec<WaitingInHeapDto>,
}

/// Claims the next item of the queue over some heaps.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ClaimRequest)]
pub struct ClaimRequestDto {
    /// Up to 20 heaps, each `team/heap` by slug. A heap named twice counts once. None means all your agent's heaps; a
    /// named heap outside them gives no work.
    #[serde(default)]
    pub heaps: Vec<String>,
    /// The agent's name: the host the loop runs on, trimmed, at most 64 characters, without control characters. The
    /// claim makes the agent when it is new and records it on the run. Absent or blank means no agent: the claim takes
    /// from your default set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// Says a run reached the turn's goal.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ReachedRequest)]
pub struct ReachedRequestDto {
    /// What the run did, in a line or two: plain text, 1 to 2,000 characters.
    pub result: String,
    /// Up to 10 absolute `http` or `https` addresses of up to 2,000 characters.
    #[serde(default)]
    pub links: Vec<String>,
    /// The stable state the item reached, when it went past the turn's goal: `defined`, for a note made a defined task
    /// in a turn to `with_context`. Left out, the item is checked against the turn's goal. A stage below the goal, or
    /// any stage in a turn to `done`, is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<StageDto>,
}

/// Says a run found nothing to do for the turn's goal.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = HandBackRequest)]
pub struct HandBackRequestDto {
    /// Why there was nothing to do, in a line or two: plain text, 1 to 2,000 characters.
    pub reason: String,
}

/// Ends a run by watching its own pull request.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = WatchRequest)]
pub struct WatchRequestDto {
    /// The pull request: `http` or `https`, then `<host>/<owner>/<repo>/pull/<number>`, with one trailing `/` allowed.
    #[schema(example = "https://github.com/acme/app/pull/12")]
    pub url: String,
}

/// An open watch on an open item: the pull request its turn waits on.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Watch)]
pub struct WatchDto {
    /// The watching turn, which `POST /work/watches/{turn}/fire` names.
    pub turn_id: Uuid,
    /// Five characters, unique within the heap.
    #[schema(example = "k3x9a")]
    pub key: String,
    pub title: String,
    pub heap: ItemHeapDto,
    pub url: String,
    /// UTC milliseconds: when the watch began. Only what is newer brings the item back.
    pub since: i64,
}

/// The open watches of some heaps.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Watches)]
pub struct WatchesDto {
    pub watches: Vec<WatchDto>,
}

/// What came while a pull request was watched.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = FireWatchRequest)]
pub struct FireWatchRequestDto {
    /// One markdown line per thing that came, which the server adds to the comment after `Back from watching <url>:`:
    /// checked as a comment body is, and short enough for the whole comment to fit.
    pub what: String,
}

/// Ends a run that has not ended, and records what it cost.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = FinishRequest)]
pub struct FinishRequestDto {
    /// What the run cost in US dollars: from 0 to 1,000,000. Set once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Why the run failed, for a run that ends without reaching the goal or asking: plain text, cut to 2,000
    /// characters. Ignored for a run that ended another way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Whether the run stopped because the agent tool hit the account's usage limit. A run that hasn't ended then
    /// ends as `limited`, not failed, unless it lapsed or asked. Left out, false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
    /// When the run's agent tool started, in UTC milliseconds. Set once: a later value for a run that has one is
    /// ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_started_at: Option<i64>,
    /// When the run's agent tool exited, in UTC milliseconds; not before `tool_started_at` when both are sent. Set
    /// once: a later value for a run that has one is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_ended_at: Option<i64>,
    /// The agent tool that ran it. Trimmed and cut to 100 characters; blank is the same as left out. Replaces what
    /// was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// The model it used. Trimmed and cut to 100 characters; blank is the same as left out. Replaces what was
    /// recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// When the usage limit the run stopped at resets, in UTC milliseconds. Kept only for a run this request ends as
    /// `limited`, and ignored otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resets_at: Option<i64>,
    /// Which window that limit is, such as `five_hour`. Trimmed and cut to 100 characters; blank is the same as left
    /// out. Kept only for a run this request ends as `limited`, and ignored otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_window: Option<String>,
}

/// Finishes the review of a run, and records what it cost and left.
#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ReviewFinishRequest)]
pub struct ReviewFinishRequestDto {
    /// What the review cost in US dollars: from 0 to 1,000,000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// The model it used. Trimmed and cut to 100 characters; blank is the same as left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Why the review failed: plain text, cut to 2,000 characters; blank is the same as left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Up to 3 `https` addresses the review left, each of up to 2,000 characters.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

/// A heap the agent takes work from, with how many open turns the caller opened in it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AgentHeap)]
pub struct AgentHeapDto {
    #[serde(flatten)]
    pub heap: ItemHeapDto,
    /// Open turns in this heap that the caller opened, with or without a run. A teammate's aren't counted.
    pub held: u32,
}

/// The heaps a person's agent takes work from.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AgentHeaps)]
pub struct AgentHeapsDto {
    /// Heaps of the teams the person is in now, archived ones included, by team slug then heap slug.
    pub heaps: Vec<AgentHeapDto>,
}

/// One of a person's agents.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Agent)]
pub struct AgentDto {
    pub id: Uuid,
    /// The host name the loop sends when it claims.
    pub name: String,
    /// When the agent was made, in UTC milliseconds.
    pub created_at: i64,
    /// When a claim last named the agent, in UTC milliseconds; `null` if none has.
    pub last_claim_at: Option<i64>,
    /// How long ago a claim last named the agent, counted in calendar days in the request's timezone: "today",
    /// "2 days ago", "3 weeks ago".
    /// `null` if none has.
    pub last_claim_label: Option<String>,
    /// The heaps in the agent's own set, which it takes work from instead of your default set when it has any. Of
    /// teams you are a member of now, archived ones included, ordered by team slug then heap slug.
    pub heaps: Vec<AgentHeapDto>,
    /// The agent's last run that ended at the agent tool's usage limit; `null` if none has. It is when the agent last
    /// hit the limit, not whether it is held now: compare `resets_at` with the time.
    pub last_limit: Option<AgentLimitDto>,
}

/// A run of an agent that ended at the agent tool's usage limit.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AgentLimit)]
pub struct AgentLimitDto {
    /// When the run ended, in UTC milliseconds.
    pub at: i64,
    /// When the limit resets, in UTC milliseconds; `null` if the tool didn't say, and for runs made before it was kept.
    pub resets_at: Option<i64>,
    /// Which window the limit is, such as `five_hour`; `null` if the tool didn't say.
    pub window: Option<String>,
    /// The item the run held; `null` when you are no longer a member of its heap's team.
    pub item: Option<ItemRefDto>,
    /// The heap that item is in, archived or not; `null` exactly when `item` is.
    pub heap: Option<ItemHeapDto>,
    /// Whether the agent is held by this limit now: its reset time is still ahead and the agent hasn't claimed since.
    /// `false` when no reset time is known.
    pub held: bool,
    /// The limit with its window, in words: "5-hour usage limit", "weekly usage limit", or just "usage limit".
    pub window_label: String,
    /// How long ago the run ended, in the caller's timezone: "today", "yesterday", "4 days ago".
    pub ago_label: String,
    /// When the run ended, to the minute, in the caller's timezone: "yesterday at 09:12".
    pub at_label: String,
    /// When the limit resets, in the caller's timezone: "17:40" today, "Thu 09:00" this week, "12 Mar 09:00" later;
    /// set exactly when `held` is.
    pub resets_label: Option<String>,
}

/// A person's agents.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Agents)]
pub struct AgentsDto {
    /// Ordered by name, then ID.
    pub agents: Vec<AgentDto>,
}

/// An item the agent holds, with where it is.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = HeldItem)]
pub struct HeldItemDto {
    pub key: String,
    pub title: String,
    pub team_slug: String,
    pub heap_slug: String,
}

/// What adding a heap to the agent's heaps, or taking one out, or removing an agent, did.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AgentHeapChange)]
pub struct AgentHeapChangeDto {
    /// Whether this request changed the set: false when the heap was already in (adding) or wasn't (taking out).
    pub changed: bool,
    /// The whole set written after the request: your default set, as `GET /me/agent-heaps` gives it, or the own heaps
    /// of the agent the request names. Empty for a request that removes an agent, previewed or done.
    pub heaps: Vec<AgentHeapDto>,
    /// The items whose turns are taken back by taking the heap out: the heap's and those of the heaps made from its
    /// items that the set reached only through it. With `changed` false, what would be. Always present, and empty
    /// when adding.
    #[serde(default)]
    pub taken_back: Vec<HeldItemDto>,
    /// The items whose turns have a run going: they stay open until their last run ends, and are taken back then
    /// unless the run ended the turn. Always present, and empty when adding.
    #[serde(default)]
    pub finishing: Vec<HeldItemDto>,
}

/// The person's comments a run has not been shown yet.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = NewComments)]
pub struct NewCommentsDto {
    /// The key of the run's item.
    pub key: String,
    /// The comments the item's person wrote since the run last was shown any, in number order. Each is returned once.
    pub comments: Vec<CommentDto>,
}
