//! Runs: one go an agent has at the turn of an item (architecture.md, Data model).
//!
//! A run is claimed from the queue, holds one item, and ends one of seven ways. An agent that goes quiet is not waited
//! for: a run nobody has heard from in [`CLAIM_LAPSE`] counts as ended, failed, wherever it is read, and is written
//! as failed the next time something touches it (architecture.md, Data model, Runs).

use std::fmt;

use crate::comment::CommentNumber;
use crate::handle::{Handle, ItemKey};
use crate::heap::Heap;
use crate::ids::coded_enum;
use crate::item::{Item, Kind, Need, Stage};
use crate::text::parse_required;
use crate::turn::Goal;
use crate::validation::Field;
use crate::{AgentId, Duration, ItemId, RunId, Timestamp, TurnId, UserId, ValidationError};

/// How long a run may go without being heard from, by a heartbeat or a write, before it lapses.
pub const CLAIM_LAPSE: Duration = Duration::from_minutes(30);

/// How long after a run ended its review may start.
pub const REVIEW_START_WINDOW: Duration = Duration::from_hours(1);

/// How long after a review started it may still add items.
pub const REVIEW_GRANT: Duration = Duration::from_minutes(30);

/// Most links a review carries.
pub const REVIEW_MAX_LINKS: usize = 3;

/// How many runs in a row a turn may fail before it is stuck.
pub const STUCK_AFTER: u32 = 3;

/// Why a lapsed run failed.
pub const LAPSE_FAILURE: &str = "Nothing was heard from the run for 30 minutes.";

/// What the queue multiplies an item's score by when a run has already worked on its send, so half-done work goes on
/// before new work of about the same importance, and only something much more important passes it. The agents'
/// queue only: the person's lists rank by the plain score.
pub const STARTED_BOOST: f64 = 3.0;

/// Most heaps the queue is asked about at once.
pub const MAX_QUEUE_HEAPS: usize = 20;

coded_enum! {
    /// How a run ended.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum RunEnd {
        /// It said the turn's goal was reached, and the check passed.
        Reached = "reached",
        /// It asked one or more questions, and the person has the item.
        Asked = "asked",
        /// It ended without either, or went quiet. Counts toward a stuck turn.
        Failed = "failed",
        /// The person took the turn back while the run was live. Not a failure.
        TakenBack = "taken_back",
        /// It found nothing to do for the goal and gave the turn back to the person. Not a failure.
        HandedBack = "handed_back",
        /// It stopped because the account hit the agent tool's usage limit. Not a failure: the turn's failed runs are
        /// left as they are, and the queue gives its item first place.
        Limited = "limited",
        /// It waits on its own pull request, and the turn stays open with a watch. Not a failure.
        Watching = "watching",
    }
}

coded_enum! {
    /// What a run reached when it ended as [`RunEnd::Reached`]: the stage its item is at after the reach, or that its
    /// note became other items.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RunReached {
        WithContext = "with_context",
        Defined = "defined",
        Became = "became",
    }
}

impl RunReached {
    /// What an item at `stage` reached, or `None` for a stage no run reaches: as written.
    pub const fn from_stage(stage: Stage) -> Option<Self> {
        match stage {
            Stage::AsWritten => None,
            Stage::WithContext => Some(Self::WithContext),
            Stage::Defined => Some(Self::Defined),
        }
    }

    /// The stage this is, or `None` for became.
    pub const fn stage(self) -> Option<Stage> {
        match self {
            Self::WithContext => Some(Stage::WithContext),
            Self::Defined => Some(Stage::Defined),
            Self::Became => None,
        }
    }
}

/// What a run says it reached, or why it handed the turn back: trimmed, 1 to 2,000 characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResult(String);

impl RunResult {
    pub const MAX_CHARS: usize = 2_000;

    pub fn parse(raw: &str) -> Result<Self, ValidationError> {
        parse_required(raw, Field::Result, Self::MAX_CHARS).map(Self)
    }

    /// Why a run handed the turn back, which is stored as its result: the same text rules, reported as `reason`.
    pub fn parse_reason(raw: &str) -> Result<Self, ValidationError> {
        parse_required(raw, Field::Reason, Self::MAX_CHARS).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A link a run reached with: an absolute `http` or `https` address of up to 2,000 characters, with no `@` before the
/// host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunLink(String);

impl RunLink {
    pub const MAX_CHARS: usize = 2_000;
    /// Most links one run carries.
    pub const MAX_COUNT: usize = 10;

    pub fn parse(raw: &str) -> Result<Self, ValidationError> {
        Self::parse_as(raw, Field::Links)
    }

    /// [`Self::parse`] for a link that is another field, such as a review's: the same rule, reported against `field`.
    pub fn parse_as(raw: &str, field: Field) -> Result<Self, ValidationError> {
        Self::check(raw, field, true)
    }

    /// A link read back from storage, reported against `field`: every rule of [`Self::parse_as`] but the one on `@` in
    /// the address's authority, which links stored before it may break. Whoever uses such a link applies the rule.
    pub fn from_stored(raw: &str, field: Field) -> Result<Self, ValidationError> {
        Self::check(raw, field, false)
    }

    /// [`Self::parse_as`] that lets an `@` in the authority through, for a link the person writes for people to
    /// open, such as a heap's clone address with a user name in it. Never for a link an agent hands to a tool.
    pub(crate) fn parse_with_userinfo(raw: &str, field: Field) -> Result<Self, ValidationError> {
        Self::check(raw, field, false)
    }

    /// `refuse_userinfo`: whether an `@` in the authority refuses the link. `https://github.com@evil.example/...` reads
    /// as github.com and goes to evil.example.
    fn check(raw: &str, field: Field, refuse_userinfo: bool) -> Result<Self, ValidationError> {
        let text = parse_required(raw, field, Self::MAX_CHARS)?;
        let lowered = text.to_ascii_lowercase();
        let rest = lowered
            .strip_prefix("https://")
            .or_else(|| lowered.strip_prefix("http://"))
            .ok_or(ValidationError::FieldInvalid { field })?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let userinfo = refuse_userinfo && host.contains('@');
        let dirty = text.chars().any(|c| c.is_whitespace() || c.is_control());
        if host.is_empty() || userinfo || dirty {
            return Err(ValidationError::FieldInvalid { field });
        }
        Ok(Self(text))
    }

    /// Checks `raw` as a run's whole list of links.
    pub fn parse_all<S: AsRef<str>>(raw: &[S]) -> Result<Vec<Self>, ValidationError> {
        if raw.len() > Self::MAX_COUNT {
            return Err(ValidationError::FieldInvalid { field: Field::Links });
        }
        raw.iter().map(|link| Self::parse(link.as_ref())).collect()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A pull request a run watches: a [`RunLink`] whose path is `/<owner>/<repo>/pull/<number>`, with one trailing `/`
/// allowed. The host is any: `gh` decides whether it can read it. No `@` before the host, as for a [`RunLink`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestLink {
    link: RunLink,
    number: u64,
}

impl PullRequestLink {
    pub fn parse(raw: &str) -> Result<Self, ValidationError> {
        Self::from_link(RunLink::parse_as(raw, Field::Url)?)
    }

    /// An address read back from storage: [`Self::parse`] without the rule on `@` in the authority
    /// ([`RunLink::from_stored`]).
    pub fn from_stored(raw: &str) -> Result<Self, ValidationError> {
        Self::from_link(RunLink::from_stored(raw, Field::Url)?)
    }

    fn from_link(link: RunLink) -> Result<Self, ValidationError> {
        let after_scheme = link.as_str().split_once("://").map_or("", |(_, rest)| rest);
        let path = after_scheme.split_once('/').map_or("", |(_, path)| path);
        let path = path.strip_suffix('/').unwrap_or(path);
        let parts: Vec<&str> = path.split('/').collect();
        let number = match parts.as_slice() {
            [owner, repo, "pull", number]
                if !owner.is_empty() && !repo.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
            {
                number.parse().ok()
            }
            _ => None,
        };
        let number = number.ok_or(ValidationError::FieldInvalid { field: Field::Url })?;
        Ok(Self { link, number })
    }

    pub fn as_str(&self) -> &str {
        self.link.as_str()
    }

    /// The pull request's number, the last part of its address: 276 for `…/pull/276`.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The same address as a run's link, which is how the watching run carries it.
    pub fn to_run_link(&self) -> RunLink {
        self.link.clone()
    }
}

/// How a run ended and what it left behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunEnded {
    pub end: RunEnd,
    pub at: Timestamp,
    /// What the run said it reached. Set exactly when it ended as [`RunEnd::Reached`] or [`RunEnd::HandedBack`],
    /// where it is the reason.
    pub result: Option<RunResult>,
    pub links: Vec<RunLink>,
    /// What it reached. Set exactly when it ended as [`RunEnd::Reached`], by a run that ended after this was recorded.
    pub reached: Option<RunReached>,
    /// Why it failed. Set exactly when it ended as [`RunEnd::Failed`].
    pub failure: Option<String>,
    /// When the usage limit the run stopped at resets, as the loop reported. Set only for a run that ended as
    /// [`RunEnd::Limited`]; `None` when not said, and for runs before it was kept.
    pub limit_resets_at: Option<Timestamp>,
    /// Which window that limit is (such as `five_hour`), as the loop reported. Same cases as `limit_resets_at`.
    pub limit_window: Option<String>,
}

/// A review of a run that ended: a short second pass that may add items linked to the run (architecture.md, Data
/// model, Runs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunReview {
    pub started_at: Timestamp,
    /// `None` until the review is finished.
    pub ended_at: Option<Timestamp>,
    /// What the review cost, in millionths of a US dollar.
    pub cost_micro_usd: Option<i64>,
    pub model: Option<String>,
    pub failure: Option<String>,
    pub links: Vec<RunLink>,
}

impl RunReview {
    /// Whether the review may still add items at `now`: not finished, and started less than [`REVIEW_GRANT`] ago.
    pub fn grants_at(&self, now: Timestamp) -> bool {
        self.ended_at.is_none() && now.since(self.started_at) < REVIEW_GRANT
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: RunId,
    pub item_id: ItemId,
    pub turn_id: TurnId,
    /// The user the run belongs to: whoever claimed it. Nobody else may use it.
    pub user_id: UserId,
    pub started_at: Timestamp,
    /// When the run was last heard from: a heartbeat or a write made in it.
    pub heard_at: Timestamp,
    /// The item's stage when the run started.
    pub from_stage: Stage,
    /// `None` while the run has not ended.
    pub ended: Option<RunEnded>,
    /// What the run cost, in millionths of a US dollar. Set once, by `finish`.
    pub cost_micro_usd: Option<i64>,
    /// When the agent tool started and exited, as the loop saw it. Each set once, by `finish`; `None` for a run whose
    /// tool never started and for runs made before they were recorded.
    pub tool_started_at: Option<Timestamp>,
    pub tool_ended_at: Option<Timestamp>,
    /// The agent tool that ran it and the model it used. Set by `finish`; `None` when not recorded.
    pub tool: Option<String>,
    pub model: Option<String>,
    /// The agent that claimed the run, when the claim named one.
    pub agent_id: Option<AgentId>,
    /// The highest number among its item's comments the run has been shown: those there at claim, and those the
    /// run was given since (architecture.md, Data model, Runs).
    pub comments_shown: u32,
    /// The run's review, once one started. `None` before.
    pub review: Option<RunReview>,
}

impl Run {
    /// A run started at `now` by `user_id` on `item`, whose open turn is `turn_id`.
    pub fn start(id: RunId, item: &Item, turn_id: TurnId, user_id: UserId, now: Timestamp) -> Self {
        Self {
            id,
            item_id: item.id,
            turn_id,
            user_id,
            started_at: now,
            heard_at: now,
            from_stage: item.stage,
            ended: None,
            cost_micro_usd: None,
            tool_started_at: None,
            tool_ended_at: None,
            tool: None,
            model: None,
            agent_id: None,
            comments_shown: 0,
            review: None,
        }
    }

    /// Whether the run has not ended and was heard from less than [`CLAIM_LAPSE`] before `now`.
    pub fn is_live(&self, now: Timestamp) -> bool {
        self.ended.is_none() && now.since(self.heard_at) < CLAIM_LAPSE
    }

    /// Whether the run has not ended but has gone quiet for [`CLAIM_LAPSE`]. It counts as ended, failed.
    pub fn is_lapsed(&self, now: Timestamp) -> bool {
        self.ended.is_none() && !self.is_live(now)
    }

    /// Checks that a review may start at `now`: the run ended, no more than [`REVIEW_START_WINDOW`] ago, and has no
    /// review yet.
    pub fn check_review_start(&self, now: Timestamp) -> Result<(), RunError> {
        let ended = self.ended.as_ref().ok_or(RunError::NotEnded)?;
        if now.since(ended.at) > REVIEW_START_WINDOW {
            return Err(RunError::ReviewTooLate);
        }
        if self.review.is_some() {
            return Err(RunError::ReviewStarted);
        }
        Ok(())
    }

    /// Checks that the run's review may still add items at `now`; a run with no review, or a finished one, or one
    /// past its [`REVIEW_GRANT`], is [`RunError::ReviewOver`].
    pub fn check_review_grant(&self, now: Timestamp) -> Result<(), RunError> {
        match &self.review {
            Some(review) if review.grants_at(now) => Ok(()),
            _ => Err(RunError::ReviewOver),
        }
    }

    /// The run's review, when it has one that isn't finished; otherwise [`RunError::ReviewOver`].
    pub fn open_review(&self) -> Result<&RunReview, RunError> {
        match &self.review {
            Some(review) if review.ended_at.is_none() => Ok(review),
            _ => Err(RunError::ReviewOver),
        }
    }

    /// This run ended as `end` at `at`.
    #[must_use]
    pub fn ended_as(
        &self,
        end: RunEnd,
        at: Timestamp,
        result: Option<RunResult>,
        links: Vec<RunLink>,
        failure: Option<String>,
    ) -> Self {
        Self {
            ended: Some(RunEnded {
                end,
                at,
                result,
                links,
                reached: None,
                failure,
                limit_resets_at: None,
                limit_window: None,
            }),
            ..self.clone()
        }
    }

    /// This run ended as [`RunEnd::Limited`] at `at`, with when the usage limit resets and which window it is, as the loop
    /// reported. Only a limited run keeps them.
    #[must_use]
    pub fn ended_limited(
        &self,
        at: Timestamp,
        limit_resets_at: Option<Timestamp>,
        limit_window: Option<String>,
    ) -> Self {
        let mut limited = self.ended_as(RunEnd::Limited, at, None, Vec::new(), None);
        if let Some(ended) = limited.ended.as_mut() {
            ended.limit_resets_at = limit_resets_at;
            ended.limit_window = limit_window;
        }
        limited
    }

    /// This run, which has ended as reached, recording what it `reached`.
    #[must_use]
    pub fn reaching(self, reached: RunReached) -> Self {
        Self {
            ended: self.ended.map(|ended| RunEnded {
                reached: Some(reached),
                ..ended
            }),
            ..self
        }
    }
}

/// A rule using a run broke.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// The run has ended or lapsed, or its turn is no longer open.
    #[error("This run is over.")]
    Over,
    /// A review started on a run that hasn't ended.
    #[error("This run hasn't ended: a review starts after it.")]
    NotEnded,
    /// A review started more than [`REVIEW_START_WINDOW`] after the run ended.
    #[error("A run is reviewed within an hour of its end.")]
    ReviewTooLate,
    /// A review started on a run that has one.
    #[error("This run already has a review.")]
    ReviewStarted,
    /// A write in a review that hasn't started, has finished, or ran past its grant.
    #[error("This review is over.")]
    ReviewOver,
    /// A write in a run names an item other than the run's.
    #[error("This run is for item {key}.")]
    WrongItem { key: ItemKey },
    /// The cost of the run was sent before: it is set once.
    #[error("The run's cost is already recorded.")]
    CostRecorded,
    /// A watch asked while the item has an open question: it waits for the person, not for a pull request.
    #[error("This item waits for the person: a run that asked can't also watch. It comes back when they reply.")]
    WatchWhileAsking,
    /// A write only the person makes, tried inside a run.
    #[error("{0}")]
    Forbidden(RunForbidden),
    /// The person commented while the run worked, and the run ends before it has seen the comment. The comments are
    /// marked shown by the same refusal, so the run's next try goes through.
    #[error("{0}")]
    UnshownComments(UnshownComments),
}

/// The person's comments a run is shown with the refusal of an end write, as text any client prints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnshownComments {
    pub key: ItemKey,
    /// Each comment's number, its author's name and its body.
    pub comments: Vec<(CommentNumber, String, String)>,
}

impl fmt::Display for UnshownComments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The comments come first and the instruction last, so a client that appends to the last line (the CLI adds the
        // error code) leaves a comment's body alone.
        for (number, author, body) in &self.comments {
            write!(
                f,
                "New comment from {author} while you work ({}.c{number}):\n{body}\n\n",
                self.key
            )?;
        }
        f.write_str("The person commented while this run worked. Act on it, then run the command again.")?;
        Ok(())
    }
}

/// What a run is refused, and the message it gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunForbidden {
    /// Anything outside what a run may write.
    Person,
    /// Closing a task as done, which an agent never does: it proposes closing, and the person agrees.
    Done,
    /// Adding a reminder, which a run does not: it adds tasks and notes.
    AddReminder,
    /// Adding an item with no context, which a run never does.
    AddNeedsContext,
    /// Sending what it adds, which a run never does: the person sends it on.
    AddSent,
    /// A task made in a split with a need above the note's.
    NeedAboveOrigin { highest: Need },
    /// An item a review adds with a need above its run's item's.
    NeedAboveRunItem { highest: Need },
    /// A block on an item that no run of this turn made from the run's item.
    BlockerNotMade,
}

impl fmt::Display for RunForbidden {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Person => f.write_str("Only the person does that."),
            Self::Done => f.write_str(
                "An agent never closes a task. When nothing is left, propose closing with `upheap question propose-done`.",
            ),
            Self::AddReminder => f.write_str("A run adds tasks and notes, not reminders."),
            Self::AddNeedsContext => f.write_str("What a run adds needs a context."),
            Self::AddSent => f.write_str("A run doesn't send what it adds: the person sends it on."),
            Self::NeedAboveOrigin { highest } => write!(
                f,
                "An agent never gives a need above the note's, which is {}.",
                highest.code()
            ),
            Self::NeedAboveRunItem { highest } => write!(
                f,
                "A review never gives a need above its run's item's, which is {}.",
                highest.code()
            ),
            Self::BlockerNotMade => f.write_str("An agent sets blocks only among the items it made in this turn."),
        }
    }
}

/// The first condition of a goal that an item does not meet, as `work reached` reports it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotReached {
    /// A heap made from the note has no context.
    #[error("Heap {slug}, made from this item, needs a context.")]
    MadeHeapNeedsContext { slug: Handle },
    /// A heap made from the note has no open item made from the note.
    #[error("Heap {slug}, made from this item, needs a task or a note.")]
    MadeHeapEmpty { slug: Handle },
    /// An open note made from the note, in a heap made from it, has no context.
    #[error("Note {key}, made from this item, needs a context.")]
    MadeNoteNeedsContext { key: ItemKey },
    /// An open task made from the note, in a split, has no context or no step.
    #[error("Task {key}, made from this item, needs a context and a step.")]
    MadeTaskNotDefined { key: ItemKey },
    #[error("The item is closed.")]
    Closed,
    #[error("The item has no context yet.")]
    NoContext,
    #[error("The item is a note; a defined item is a task.")]
    NotATask,
    #[error("The task has no steps.")]
    NoSteps,
    #[error("The item has an open question.")]
    OpenQuestion,
    #[error("A task reaches done when the person agrees to close it. Propose it with `upheap question propose-done`.")]
    DoneByProposal,
}

/// Checks that `item` is at `goal`, as it is now: `open_questions` is how many open questions it has and `live_steps`
/// how many steps it has that are not dropped.
///
/// - `with_context`: open, a description, no open question.
/// - `defined`: open, a task, a description, a step, no open question.
/// - `done`: never passes: the person agrees to a done proposal, which ends the turn as reached.
pub fn reached_check(item: &Item, goal: Goal, open_questions: usize, live_steps: usize) -> Result<(), NotReached> {
    if goal == Goal::Done {
        return Err(NotReached::DoneByProposal);
    }
    if item.is_closed() {
        return Err(NotReached::Closed);
    }
    if goal == Goal::Defined && item.kind != Kind::Task {
        return Err(NotReached::NotATask);
    }
    if item.description.is_none() {
        return Err(NotReached::NoContext);
    }
    if goal == Goal::Defined && live_steps == 0 {
        return Err(NotReached::NoSteps);
    }
    if open_questions > 0 {
        return Err(NotReached::OpenQuestion);
    }
    Ok(())
}

/// The goal a run's item is checked against when it reports reaching `stage` in a turn to `turn_goal`. No stage is the
/// turn's goal. A stage is allowed when the goal is a stage and `stage` is at or past it; any other is
/// [`ValidationError::NotAllowed`] on `stage`.
pub fn reported_goal(turn_goal: Goal, stage: Option<Stage>) -> Result<Goal, ValidationError> {
    let Some(stage) = stage else {
        return Ok(turn_goal);
    };
    match turn_goal.stage() {
        Some(goal) if stage >= goal => Ok(match stage {
            Stage::AsWritten | Stage::WithContext => Goal::WithContext,
            Stage::Defined => Goal::Defined,
        }),
        _ => Err(ValidationError::NotAllowed { field: Field::Stage }),
    }
}

/// Checks that a note can become the items made from it: it has no open question (`open_questions`), and each open
/// task in `made` (an item made from it with how many steps it has that are not dropped) has a description and a step.
/// Closed items and notes made from it are not checked.
pub fn split_reached_check(open_questions: usize, made: &[(Item, usize)]) -> Result<(), NotReached> {
    if open_questions > 0 {
        return Err(NotReached::OpenQuestion);
    }
    let undefined = made.iter().find(|(item, live_steps)| {
        item.kind == Kind::Task && !item.is_closed() && (item.description.is_none() || *live_steps == 0)
    });
    match undefined {
        Some((item, _)) => Err(NotReached::MadeTaskNotDefined { key: item.key }),
        None => Ok(()),
    }
}

/// Checks the heaps made from a note, each with the items made from the note that are in it: a heap has a context and
/// at least one open item of those, and each open note of those has a context. The first condition missed is reported,
/// heap by heap in the order given. Closed items count for nothing.
pub fn made_heaps_check(heaps: &[(Heap, Vec<Item>)]) -> Result<(), NotReached> {
    for (heap, made) in heaps {
        if heap.context.is_none() {
            return Err(NotReached::MadeHeapNeedsContext {
                slug: heap.slug.clone(),
            });
        }
        let mut open = made.iter().filter(|item| !item.is_closed()).peekable();
        if open.peek().is_none() {
            return Err(NotReached::MadeHeapEmpty {
                slug: heap.slug.clone(),
            });
        }
        if let Some(note) = open.find(|item| item.kind == Kind::Note && item.description.is_none()) {
            return Err(NotReached::MadeNoteNeedsContext { key: note.key });
        }
    }
    Ok(())
}

/// The failure text of a run that ended without saying it reached `goal` or asking a question.
pub fn default_failure(goal: Goal) -> String {
    format!(
        "The run ended without saying it reached {} or asking a question.",
        goal.phrase()
    )
}

/// Most characters of a failure text kept.
pub const MAX_FAILURE_CHARS: usize = 2_000;

/// A failure text from a tool: trimmed and cut to [`MAX_FAILURE_CHARS`] characters, on a character boundary. Not
/// refused when it is long. Blank gives `None`.
pub fn cut_failure(raw: &str) -> Option<String> {
    cut_text(raw, MAX_FAILURE_CHARS)
}

/// Most characters of a run's tool name or model kept.
pub const MAX_TOOL_TEXT_CHARS: usize = 100;

/// A tool name or model from the loop: cut like [`cut_failure`], to [`MAX_TOOL_TEXT_CHARS`] characters. Blank gives
/// `None`.
pub fn cut_tool_text(raw: &str) -> Option<String> {
    cut_text(raw, MAX_TOOL_TEXT_CHARS)
}

fn cut_text(raw: &str, limit: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(limit).collect())
}

/// Most a run may cost, in US dollars.
pub const MAX_COST_USD: f64 = 1_000_000.0;

/// A cost in US dollars as whole millionths of a dollar, rounded. Fails unless it is a finite number from 0 to
/// [`MAX_COST_USD`].
pub fn parse_cost_usd(usd: f64) -> Result<i64, ValidationError> {
    if !usd.is_finite() || !(0.0..=MAX_COST_USD).contains(&usd) {
        return Err(ValidationError::FieldInvalid { field: Field::CostUsd });
    }
    // At most 10^12, so it fits.
    Ok((usd * 1_000_000.0).round() as i64)
}

/// Checks that the tool did not exit before it started, when both times are given.
pub fn check_tool_times(started: Option<Timestamp>, ended: Option<Timestamp>) -> Result<(), ValidationError> {
    match (started, ended) {
        (Some(started), Some(ended)) if ended < started => Err(ValidationError::FieldInvalid {
            field: Field::ToolEndedAt,
        }),
        _ => Ok(()),
    }
}

/// A usage limit's window as words, with the limit: `five_hour` reads "5-hour usage limit", `seven_day` and its
/// per-model forms (`seven_day_opus`) read "weekly usage limit", and any other or none just "usage limit".
pub fn describe_limit_window(window: Option<&str>) -> &'static str {
    match window {
        Some("five_hour") => "5-hour usage limit",
        Some(window) if window.starts_with("seven_day") => "weekly usage limit",
        _ => "usage limit",
    }
}

/// Until when a usage limit holds the agent whose run it stopped at `at`: its reset time, while that is still ahead
/// of `as_of` and the agent hasn't claimed since. The hold lives only in the running loop, so a restarted loop, or a
/// second one on the same host, may claim before the reset; that claim, after the limited run's own, ends it here.
/// `None` when no reset time is known.
pub fn limit_held_until(
    at: Timestamp,
    resets_at: Option<Timestamp>,
    last_claim_at: Option<Timestamp>,
    as_of: Timestamp,
) -> Option<Timestamp> {
    resets_at.filter(|resets_at| *resets_at > as_of && last_claim_at.is_none_or(|claim| claim <= at))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use googletest::prelude::*;
    use uuid::Uuid;

    use super::*;
    use crate::heap::HeapPolicy;
    use crate::item::{Description, ItemState, Need, NewItem, Title};
    use crate::text::{Context, Name};
    use crate::{HeapId, TeamId, Version};

    fn at(minutes: i64) -> Timestamp {
        Timestamp::from_millis(Duration::from_minutes(minutes).as_millis()).expect("in range")
    }

    #[gtest]
    fn a_limit_window_reads_as_words() {
        expect_that!(describe_limit_window(Some("five_hour")), eq("5-hour usage limit"));
        expect_that!(describe_limit_window(Some("seven_day")), eq("weekly usage limit"));
        expect_that!(describe_limit_window(Some("seven_day_opus")), eq("weekly usage limit"));
        expect_that!(describe_limit_window(Some("overage")), eq("usage limit"));
        expect_that!(describe_limit_window(None), eq("usage limit"));
    }

    #[gtest]
    fn a_limit_holds_until_its_reset_unless_the_agent_claimed_since() {
        // Stopped at minute 10, resets at minute 60.
        expect_that!(
            limit_held_until(at(10), Some(at(60)), Some(at(5)), at(30)),
            some(eq(at(60)))
        );
        expect_that!(limit_held_until(at(10), Some(at(60)), Some(at(5)), at(60)), none());
        expect_that!(limit_held_until(at(10), Some(at(60)), Some(at(20)), at(30)), none());
        expect_that!(limit_held_until(at(10), None, Some(at(5)), at(30)), none());
    }

    fn item() -> Item {
        let fields = NewItem {
            kind: Kind::Note,
            title: Title::parse("Rotate the certs").expect("valid"),
            description: None,
            need: Need::Expected,
            effort: None,
            impact: None,
            due: None,
            arrives_at: None,
            tags: BTreeSet::new(),
            parameters: BTreeMap::new(),
            origin: None,
            blocked_by: None,
        };
        Item::new(
            ItemId::from_uuid(Uuid::from_u128(3)),
            HeapId::from_uuid(Uuid::from_u128(2)),
            ItemKey::parse("k3x9a").expect("valid"),
            fields,
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        )
    }

    fn with_context(mut item: Item) -> Item {
        item.description = Description::parse("Why and how").expect("valid");
        item
    }

    #[gtest]
    fn a_reported_stage_must_be_at_or_past_the_goal() {
        expect_that!(reported_goal(Goal::WithContext, None), ok(eq(&Goal::WithContext)));
        expect_that!(reported_goal(Goal::Defined, None), ok(eq(&Goal::Defined)));
        expect_that!(reported_goal(Goal::Done, None), ok(eq(&Goal::Done)));
        expect_that!(
            reported_goal(Goal::WithContext, Some(Stage::WithContext)),
            ok(eq(&Goal::WithContext))
        );
        expect_that!(
            reported_goal(Goal::WithContext, Some(Stage::Defined)),
            ok(eq(&Goal::Defined))
        );
        let refused = ValidationError::NotAllowed { field: Field::Stage };
        expect_that!(
            reported_goal(Goal::Defined, Some(Stage::WithContext)),
            err(eq(&refused))
        );
        expect_that!(
            reported_goal(Goal::WithContext, Some(Stage::AsWritten)),
            err(eq(&refused))
        );
        expect_that!(reported_goal(Goal::Done, Some(Stage::Defined)), err(eq(&refused)));
    }

    fn task(mut item: Item) -> Item {
        item.kind = Kind::Task;
        item
    }

    fn run() -> Run {
        Run::start(
            RunId::from_uuid(Uuid::from_u128(50)),
            &item(),
            TurnId::from_uuid(Uuid::from_u128(40)),
            UserId::from_uuid(Uuid::from_u128(10)),
            at(0),
        )
    }

    #[gtest]
    fn a_note_reaches_with_context_when_it_has_a_description_and_no_open_question() {
        let note = item();
        expect_that!(
            reached_check(&note, Goal::WithContext, 0, 0),
            err(eq(&NotReached::NoContext))
        );
        let note = with_context(note);
        expect_that!(reached_check(&note, Goal::WithContext, 0, 0), ok(()));
        expect_that!(
            reached_check(&note, Goal::WithContext, 1, 0),
            err(eq(&NotReached::OpenQuestion))
        );
    }

    #[gtest]
    fn a_task_reaches_defined_with_a_description_a_live_step_and_no_open_question() {
        let note = with_context(item());
        expect_that!(
            reached_check(&note, Goal::Defined, 0, 1),
            err(eq(&NotReached::NotATask))
        );
        let bare = task(item());
        expect_that!(
            reached_check(&bare, Goal::Defined, 0, 1),
            err(eq(&NotReached::NoContext))
        );
        let ready = with_context(task(item()));
        expect_that!(
            reached_check(&ready, Goal::Defined, 0, 0),
            err(eq(&NotReached::NoSteps))
        );
        expect_that!(
            reached_check(&ready, Goal::Defined, 1, 2),
            err(eq(&NotReached::OpenQuestion))
        );
        expect_that!(reached_check(&ready, Goal::Defined, 0, 2), ok(()));
    }

    #[gtest]
    fn done_never_passes_and_a_closed_item_does_not_reach_anything() {
        let ready = with_context(task(item()));
        expect_that!(
            reached_check(&ready, Goal::Done, 0, 3),
            err(eq(&NotReached::DoneByProposal))
        );
        let mut closed = with_context(item());
        closed.state = ItemState::Done {
            closed_at: Timestamp::EPOCH,
            closed_by: None,
        };
        expect_that!(
            reached_check(&closed, Goal::WithContext, 0, 0),
            err(eq(&NotReached::Closed))
        );
    }

    #[gtest]
    fn a_run_is_live_until_it_has_been_quiet_for_the_whole_lapse() {
        let run = run();

        expect_that!(run.is_live(at(0)), eq(true));
        expect_that!(run.is_live(at(29)), eq(true));
        // Exactly the lapse is lapsed: heard_at must be later than now minus the lapse.
        expect_that!(run.is_live(at(30)), eq(false));
        expect_that!(run.is_lapsed(at(30)), eq(true));
        expect_that!(run.is_lapsed(at(29)), eq(false));
    }

    #[gtest]
    fn an_ended_run_is_neither_live_nor_lapsed() {
        let ended = run().ended_as(RunEnd::Asked, at(1), None, Vec::new(), None);

        expect_that!(ended.is_live(at(2)), eq(false));
        expect_that!(ended.is_lapsed(at(2000)), eq(false));
        expect_that!(ended.ended.map(|ended| ended.end), some(eq(RunEnd::Asked)));
    }

    #[gtest]
    fn a_failure_is_trimmed_cut_on_a_character_boundary_and_never_refused() {
        expect_that!(cut_failure("  \n "), none());
        expect_that!(cut_failure("  boom \n").as_deref(), some(eq("boom")));
        let long = "é".repeat(2_500);
        let cut = cut_failure(&long).expect("some");
        expect_that!(cut.chars().count(), eq(2_000));
        expect_that!(cut.len(), eq(4_000));
    }

    #[gtest]
    fn a_tool_text_is_trimmed_cut_to_a_hundred_characters_and_blank_is_none() {
        expect_that!(cut_tool_text(" \n"), none());
        expect_that!(cut_tool_text("  claude \n").as_deref(), some(eq("claude")));
        let cut = cut_tool_text(&"é".repeat(150)).expect("some");
        expect_that!(cut.chars().count(), eq(100));
    }

    #[gtest]
    fn a_result_is_required_and_bounded() {
        expect_that!(
            RunResult::parse("  Added the context \n").map(|result| result.as_str().to_owned()),
            ok(eq("Added the context"))
        );
        expect_that!(
            RunResult::parse(" "),
            err(eq(&ValidationError::Empty { field: Field::Result }))
        );
        expect_that!(RunResult::parse(&"x".repeat(2_000)), ok(anything()));
        expect_that!(
            RunResult::parse(&"x".repeat(2_001)),
            err(eq(&ValidationError::TooLong {
                field: Field::Result,
                max: 2_000
            }))
        );
    }

    #[gtest]
    fn links_are_absolute_web_addresses_up_to_ten() {
        expect_that!(RunLink::parse("https://example.com/pr/1"), ok(anything()));
        expect_that!(RunLink::parse("HTTP://example.com"), ok(anything()));
        for bad in [
            "example.com",
            "ftp://example.com",
            "https://",
            "https:///path",
            "https://exa mple.com",
            "javascript:alert(1)",
        ] {
            expect_that!(
                RunLink::parse(bad),
                err(eq(&ValidationError::FieldInvalid { field: Field::Links })),
                "{bad}"
            );
        }
        let ten = vec!["https://example.com"; 10];
        expect_that!(RunLink::parse_all(&ten), ok(len(eq(10))));
        let eleven = vec!["https://example.com"; 11];
        expect_that!(
            RunLink::parse_all(&eleven),
            err(eq(&ValidationError::FieldInvalid { field: Field::Links }))
        );
        let long = format!("https://example.com/{}", "x".repeat(2_000));
        expect_that!(
            RunLink::parse(&long),
            err(eq(&ValidationError::TooLong {
                field: Field::Links,
                max: 2_000
            }))
        );
    }

    #[gtest]
    fn a_cost_is_a_finite_number_of_dollars_kept_in_millionths() {
        expect_that!(parse_cost_usd(0.0), ok(eq(&0)));
        expect_that!(parse_cost_usd(0.31), ok(eq(&310_000)));
        expect_that!(parse_cost_usd(1_000_000.0), ok(eq(&1_000_000_000_000)));
        for bad in [-0.01, 1_000_000.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            expect_that!(
                parse_cost_usd(bad),
                err(eq(&ValidationError::FieldInvalid { field: Field::CostUsd })),
                "{bad}"
            );
        }
    }

    #[gtest]
    fn the_default_failure_names_the_goal() {
        expect_that!(
            default_failure(Goal::WithContext),
            eq("The run ended without saying it reached with context or asking a question.")
        );
    }

    fn made(kind: Kind, description: Option<&str>, key: &str) -> Item {
        let mut item = item();
        item.kind = kind;
        item.description = description.map(|text| Description::parse(text).expect("valid").expect("some"));
        item.key = ItemKey::parse(key).expect("valid");
        item
    }

    #[gtest]
    fn a_split_is_reached_when_every_made_task_has_a_context_and_a_step() {
        let ready = made(Kind::Task, Some("Done when: certs rotate."), "a1a1a");

        expect_that!(split_reached_check(0, &[(ready, 1)]), ok(()));
    }

    #[gtest]
    fn a_split_is_not_reached_with_an_open_question() {
        let ready = made(Kind::Task, Some("Done when: certs rotate."), "a1a1a");

        expect_that!(
            split_reached_check(1, &[(ready, 1)]),
            err(eq(&NotReached::OpenQuestion))
        );
    }

    #[gtest]
    fn a_split_names_the_first_made_task_without_a_context_or_a_step() {
        let ready = made(Kind::Task, Some("Done when: certs rotate."), "a1a1a");
        let no_step = made(Kind::Task, Some("Done when: x."), "b2b2b");
        let no_context = made(Kind::Task, None, "c3c3c");

        expect_that!(
            split_reached_check(0, &[(ready.clone(), 1), (no_step.clone(), 0), (no_context, 1)]),
            err(eq(&NotReached::MadeTaskNotDefined { key: no_step.key }))
        );
    }

    #[gtest]
    fn a_split_ignores_made_notes_and_closed_tasks() {
        let note = made(Kind::Note, None, "a1a1a");
        let mut closed = made(Kind::Task, None, "b2b2b");
        closed.state = ItemState::WontDo {
            closed_at: Timestamp::from_millis(1).expect("in range"),
            closed_by: None,
        };

        expect_that!(split_reached_check(0, &[(note, 0), (closed, 0)]), ok(()));
    }

    fn made_heap(slug: &str, context: Option<&str>) -> Heap {
        Heap {
            id: HeapId::from_uuid(Uuid::from_u128(5)),
            team_id: TeamId::from_uuid(Uuid::from_u128(1)),
            slug: Handle::parse(slug, Field::Slug).expect("valid"),
            name: Name::parse("Blog move").expect("valid"),
            policy: HeapPolicy::default(),
            context: context.map(|text| Context::parse(text).expect("valid").expect("some")),
            links: Vec::new(),
            tag_order: Vec::new(),
            agents_prepare: false,
            origin_id: Some(ItemId::from_uuid(Uuid::from_u128(3))),
            archived_at: None,
            parent_id: None,
            archived_with_id: None,
            version: Version::INITIAL,
        }
    }

    #[gtest]
    fn a_made_heap_with_a_context_and_an_item_is_reached() {
        let task = made(Kind::Task, None, "a1a1a");
        let note = made(Kind::Note, Some("What this is."), "b2b2b");

        expect_that!(
            made_heaps_check(&[(made_heap("blog-move", Some("A project.")), vec![task, note])]),
            ok(())
        );
        expect_that!(made_heaps_check(&[]), ok(()));
    }

    #[gtest]
    fn a_made_heap_without_a_context_is_not_reached() {
        let task = made(Kind::Task, None, "a1a1a");

        expect_that!(
            made_heaps_check(&[(made_heap("blog-move", None), vec![task])]),
            err(eq(&NotReached::MadeHeapNeedsContext {
                slug: Handle::parse("blog-move", Field::Slug).expect("valid")
            }))
        );
    }

    #[gtest]
    fn a_made_heap_needs_an_open_item() {
        let mut closed = made(Kind::Task, None, "a1a1a");
        closed.state = ItemState::WontDo {
            closed_at: Timestamp::from_millis(1).expect("in range"),
            closed_by: None,
        };
        let heap = made_heap("blog-move", Some("A project."));
        let empty = NotReached::MadeHeapEmpty {
            slug: heap.slug.clone(),
        };

        expect_that!(made_heaps_check(&[(heap.clone(), vec![])]), err(eq(&empty.clone())));
        expect_that!(made_heaps_check(&[(heap, vec![closed])]), err(eq(&empty)));
    }

    #[gtest]
    fn a_made_note_in_a_made_heap_needs_a_context() {
        let task = made(Kind::Task, None, "a1a1a");
        let note = made(Kind::Note, None, "b2b2b");

        expect_that!(
            made_heaps_check(&[(made_heap("blog-move", Some("A project.")), vec![task, note.clone()])]),
            err(eq(&NotReached::MadeNoteNeedsContext { key: note.key }))
        );
    }

    #[gtest]
    fn a_pull_request_link_is_a_pull_page_on_any_host() {
        for raw in [
            "https://github.com/acme/app/pull/12",
            "http://github.com/acme/app/pull/12/",
            "https://git.example.org/acme/app/pull/7",
        ] {
            expect_that!(
                PullRequestLink::parse(raw).map(|link| link.as_str().to_owned()),
                ok(eq(raw))
            );
        }
        expect_that!(
            PullRequestLink::parse("http://github.com/acme/app/pull/12/").map(|link| link.number()),
            ok(eq(&12))
        );
        for raw in [
            "https://github.com/acme/app/issues/12",
            "https://github.com/acme/app/pull/12/files",
            "https://github.com/acme/app/pull/twelve",
            "https://github.com/acme/app/pull/99999999999999999999999",
            "https://github.com/acme/app/pull/",
            "https://github.com/acme/app",
            "https://github.com",
            "ftp://github.com/acme/app/pull/12",
            "github.com/acme/app/pull/12",
        ] {
            expect_that!(
                PullRequestLink::parse(raw),
                err(eq(&ValidationError::FieldInvalid { field: Field::Url }))
            );
        }
    }

    #[gtest]
    fn a_link_with_an_at_sign_in_its_authority_is_refused_unless_read_from_storage() {
        let sneaky = "https://github.com@evil.example/o/r/pull/1";
        expect_that!(
            RunLink::parse(sneaky),
            err(eq(&ValidationError::FieldInvalid { field: Field::Links }))
        );
        expect_that!(
            PullRequestLink::parse(sneaky),
            err(eq(&ValidationError::FieldInvalid { field: Field::Url }))
        );
        expect_that!(RunLink::parse("https://example.com/@user"), ok(anything()));
        expect_that!(RunLink::parse("https://example.com/p?to=a@b#@"), ok(anything()));
        expect_that!(RunLink::from_stored(sneaky, Field::Links), ok(anything()));
        expect_that!(
            PullRequestLink::from_stored(sneaky).map(|link| link.number()),
            ok(eq(&1))
        );
        expect_that!(
            PullRequestLink::from_stored("https://github.com@evil.example/o/r/issues/1"),
            err(eq(&ValidationError::FieldInvalid { field: Field::Url }))
        );
    }

    #[gtest]
    fn a_heap_link_may_carry_a_user_name() {
        let link = crate::heap::HeapLink::parse("Repository", "https://sam@bitbucket.org/acme/app");
        expect_that!(
            link.map(|link| link.url().to_owned()),
            ok(eq("https://sam@bitbucket.org/acme/app"))
        );
    }
}
