//! Turns: an item handed to an agent, and taken back (architecture.md, Data model).
//!
//! A turn is its own row, so sending an item or taking it back never conflicts with editing it (architecture.md,
//! Data model). An item has at most one open turn. Turns are never deleted: a taken-back one keeps its row.

use crate::heap::Heap;
use crate::ids::coded_enum;
use crate::item::{Item, ItemError, Kind, Stage};
use crate::run::{PullRequestLink, Run, STUCK_AFTER};
use crate::text::parse_optional;
use crate::validation::Field;
use crate::{ItemId, Timestamp, TurnId, UserId, ValidationError};

coded_enum! {
    /// How far a turn is meant to go.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Reach {
        /// To the next stable state, then back to the person.
        One = "one",
        /// On through the stable states until the work is done. Each turn still goes one stable state; the next opens
        /// when it is reached (see [`Turn::follow_on`]).
        AllTheWay = "all_the_way",
    }
}

impl Reach {
    /// The reach as people read it, in audit entries.
    pub const fn label(self) -> &'static str {
        match self {
            Self::One => "One state",
            Self::AllTheWay => "All the way",
        }
    }
}

coded_enum! {
    /// The stable state a turn goes to, worked out from the item when the turn opens.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub enum Goal {
        WithContext = "with_context",
        Defined = "defined",
        Done = "done",
    }
}

impl Goal {
    /// The goal as people read it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::WithContext => "With context",
            Self::Defined => "Defined",
            Self::Done => "Done",
        }
    }

    /// The goal in words, as a sentence names it: "with context".
    pub const fn phrase(self) -> &'static str {
        match self {
            Self::WithContext => "with context",
            Self::Defined => "defined",
            Self::Done => "done",
        }
    }

    /// The stage an item is at when a turn reaches this goal, or `None` for a goal that is not a stage: done closes
    /// the item.
    pub const fn stage(self) -> Option<Stage> {
        match self {
            Self::WithContext => Some(Stage::WithContext),
            Self::Defined => Some(Stage::Defined),
            Self::Done => None,
        }
    }
}

coded_enum! {
    /// How a turn came to be opened.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum TurnSource {
        /// The person sent the item.
        GoAhead = "go_ahead",
        /// The heap is set so agents prepare every new item.
        Prepare = "prepare",
    }
}

impl TurnSource {
    /// How the turn was opened, as people read it in audit entries.
    pub const fn label(self) -> &'static str {
        match self {
            Self::GoAhead => "Sent by a person",
            Self::Prepare => "Prepared on add",
        }
    }
}

coded_enum! {
    /// How a turn ended.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum TurnEnd {
        TakenBack = "taken_back",
        /// A run said the turn's goal was reached and the check passed, or the person set the item's stage to the goal
        /// or past it, or a claim found it there already.
        Reached = "reached",
        /// A run found nothing to do for the goal and gave the turn back to the person. Not a failure.
        HandedBack = "handed_back",
    }
}

coded_enum! {
    /// Why a turn was taken back, as its audit entry says, or why a question was withdrawn: the last two codes are only
    /// ever a question's `why`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum TakeBackWhy {
        /// The person took it back.
        TakeBack = "take_back",
        /// The person started the item.
        Started = "started",
        /// The item was closed.
        Closed = "closed",
        /// The heap was archived.
        HeapArchived = "heap_archived",
        /// The item moved to a team whose heap its person may not edit items in.
        Moved = "moved",
        /// The heap was taken out of the holder's agent heaps.
        AgentHeapRemoved = "agent_heap_removed",
        /// The holder lost access to the heap.
        AccessLost = "access_lost",
        /// Only for withdrawn questions: the turn ended because the item reached its goal.
        GoalMet = "goal_met",
        /// Only for withdrawn questions: the run handed the turn back.
        HandedBack = "handed_back",
    }
}

impl TakeBackWhy {
    /// Why the turn was taken back, or the question withdrawn, as people read it in audit entries.
    pub const fn label(self) -> &'static str {
        match self {
            Self::TakeBack => "Taken back",
            Self::Started => "Started",
            Self::Closed => "Closed",
            Self::HeapArchived => "Heap archived",
            Self::Moved => "Moved to another team",
            Self::AgentHeapRemoved => "Heap taken out of the agent's heaps",
            Self::AccessLost => "Access to the heap ended",
            Self::GoalMet => "Goal met",
            Self::HandedBack => "Handed back",
        }
    }
}

/// The optional text the person sends an agent with: trimmed, blank means none, at most 2,000 characters. Line
/// breaks are allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnLine(String);

impl TurnLine {
    pub const MAX_CHARS: usize = 2_000;

    pub fn parse(raw: &str) -> Result<Option<Self>, ValidationError> {
        parse_optional(raw, Field::Line, Self::MAX_CHARS).map(|text| text.map(Self))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How and when a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    pub end: TurnEnd,
    pub at: Timestamp,
    /// `None` when it can't be traced.
    pub by: Option<UserId>,
}

/// When and by whom a turn that reached a stable state short of done was sent back for changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redone {
    pub at: Timestamp,
    /// `None` when it can't be traced.
    pub by: Option<UserId>,
}

/// A pull request an open turn waits on: the loop checks it, and what is newer than `since` brings the item back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    pub url: PullRequestLink,
    pub since: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: TurnId,
    /// The first turn of the send this turn belongs to: its own ID for a turn a person or the prepare setting
    /// opened, copied by the next stage of an all-the-way send and by a split's turn for its task.
    pub send_id: TurnId,
    pub item_id: ItemId,
    pub reach: Reach,
    /// The stable state it goes to, fixed when it opened: a note made a task meanwhile doesn't change it.
    pub goal: Goal,
    pub line: Option<TurnLine>,
    /// `None` when it can't be traced.
    pub opened_by: Option<UserId>,
    pub source: TurnSource,
    pub opened_at: Timestamp,
    /// `None` while the turn is open.
    pub ended: Option<Ended>,
    /// Set only on a turn that ended as reached: the person asked for changes, and a new turn went to the same goal.
    pub redone: Option<Redone>,
    /// How many of its runs in a row failed. A run that asked a question sets it back to 0. At [`STUCK_AFTER`] the
    /// turn is stuck.
    pub failed_runs: u32,
    /// The pull request an open turn waits on, set by a run that ended as watching. `None` once it fires, and on a turn
    /// that ended: a watch lives only as long as its open turn.
    pub watch: Option<Watch>,
}

/// A rule opening or retrying a turn broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TurnError {
    #[error("item {item_id} already has an open turn")]
    AlreadyOpen { item_id: ItemId },
    /// A retry on an item whose turn is not stuck, or has ended.
    #[error("item {item_id} has no stuck turn")]
    NotStuck { item_id: ItemId },
    /// A go-ahead on a reminder. It must become a task first.
    #[error("item {item_id} is a reminder; make it a task before sending it to an agent")]
    NeedsNoteOrTask { item_id: ItemId },
    /// Changes asked on an item whose latest turn didn't end as reached, or was redone already, or that has an open
    /// turn, or is a reminder.
    #[error("item {item_id} has no reached turn to ask changes of")]
    NothingToRedo { item_id: ItemId },
}

/// Checks that changes may be asked on `item`, whose latest turn (by when it opened, then by ID) is `latest`, and
/// returns that turn. The heap being active and the caller's role are checked by the caller.
///
/// Fails with [`ItemError::Closed`] on a closed item, and with
/// [`TurnError::NothingToRedo`] on a reminder, an item with no turn, one whose latest turn is open, was taken back or
/// is redone already.
pub fn check_redo<'a>(item: &Item, latest: Option<&'a Turn>) -> Result<&'a Turn, RedoError> {
    if item.is_closed() {
        return Err(ItemError::Closed { item_id: item.id }.into());
    }
    latest
        .filter(|turn| item.kind != Kind::Reminder && turn.is_redoable())
        .ok_or_else(|| TurnError::NothingToRedo { item_id: item.id }.into())
}

/// Why changes can't be asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RedoError {
    #[error(transparent)]
    Item(#[from] ItemError),
    #[error(transparent)]
    Turn(#[from] TurnError),
}

/// The stage an item goes back to when changes are asked: where it was when the turn's earliest run started, or its
/// own stage when the turn has no run (a reached turn always has one).
pub fn redo_stage(item: &Item, earliest_run: Option<&Run>) -> Stage {
    earliest_run.map_or(item.stage, |run| run.from_stage)
}

impl Turn {
    /// A turn opened on `item` by `opened_by` at `now`, going to `goal`: [`goal_for`] says the default, and
    /// [`pick_goal`] checks what a person asked for.
    #[allow(clippy::too_many_arguments)] // Every one differs between the callers.
    pub fn open(
        id: TurnId,
        item: &Item,
        reach: Reach,
        goal: Goal,
        line: Option<TurnLine>,
        source: TurnSource,
        opened_by: UserId,
        now: Timestamp,
    ) -> Self {
        Self {
            id,
            send_id: id,
            item_id: item.id,
            reach,
            goal,
            line,
            opened_by: Some(opened_by),
            source,
            opened_at: now,
            ended: None,
            redone: None,
            failed_runs: 0,
            watch: None,
        }
    }

    pub const fn is_open(&self) -> bool {
        self.ended.is_none()
    }

    /// Whether the turn is open and held by someone other than `user`: its opener is known and is not `user`. A turn
    /// whose opener can't be traced is held by nobody.
    pub fn is_held_by_another(&self, user: UserId) -> bool {
        self.is_open() && self.opened_by.is_some_and(|holder| holder != user)
    }

    /// Whether someone other than `holder` had the turn at any time since `since`: it was open then or opened later,
    /// and `holder` didn't open it. Unlike [`Self::is_held_by_another`], a turn whose opener can't be traced counts as
    /// someone else's, so a check that keeps `holder` off another person's work errs on the safe side.
    pub fn was_held_by_another_since(&self, holder: Option<UserId>, since: Timestamp) -> bool {
        self.opened_by != holder && self.ended.is_none_or(|ended| ended.at >= since)
    }

    /// Where the turn ends, as a list filter reads it: its goal, except that a turn sent all the way goes to done.
    pub const fn going_to(&self) -> Goal {
        match self.reach {
            Reach::AllTheWay => Goal::Done,
            Reach::One => self.goal,
        }
    }

    /// Whether the turn's runs keep failing: it is open, and has failed [`STUCK_AFTER`] runs in a row. A stuck turn is
    /// not in the queue, and its item waits for the person.
    pub const fn is_stuck(&self) -> bool {
        self.ended.is_none() && self.failed_runs >= STUCK_AFTER
    }

    /// The turn as it reads right now: when it has a run nobody has heard from for [`crate::run::CLAIM_LAPSE`]
    /// (`lapsed_unended`), that run counts as failed though it isn't written yet (architecture.md, Data model, Runs),
    /// so `failed_runs` is one more. Every place that reads whether a turn is stuck, or how many runs failed, reads
    /// through this, so none disagrees with another. Never write the result back: the stored count only grows when a
    /// lapsed run is written.
    #[must_use]
    pub fn counting_lapse(&self, lapsed_unended: bool) -> Self {
        Self {
            failed_runs: self.failed_runs.saturating_add(u32::from(lapsed_unended)),
            ..self.clone()
        }
    }

    /// This turn ended because its goal was reached, by `by` at `now`.
    #[must_use]
    pub fn reached(&self, by: UserId, now: Timestamp) -> Self {
        Self {
            ended: Some(Ended {
                end: TurnEnd::Reached,
                at: now,
                by: Some(by),
            }),
            ..self.clone()
        }
    }

    /// The turn that opens when this one, sent all the way, is reached short of done: the same reach, line, source and
    /// opener, going to the goal [`goal_for`] says for `item` as it is once this turn is reached. `None` for a turn
    /// of one state, for one that reached done, and for a reminder, which takes no turn.
    #[must_use]
    pub fn follow_on(&self, id: TurnId, item: &Item, now: Timestamp) -> Option<Self> {
        if self.reach != Reach::AllTheWay || self.goal == Goal::Done || item.kind == Kind::Reminder {
            return None;
        }
        Some(Self {
            id,
            send_id: self.send_id,
            item_id: self.item_id,
            reach: self.reach,
            goal: goal_for(item),
            line: self.line.clone(),
            opened_by: self.opened_by,
            source: self.source,
            opened_at: now,
            ended: None,
            redone: None,
            failed_runs: 0,
            watch: None,
        })
    }

    /// The turn `task`, split from this turn's note, gets when the note becomes it: the same reach, line, source and
    /// opener, going to the goal [`goal_for`] says for `task` (done, for the defined task a split leaves). `None`
    /// unless this turn was sent all the way: a turn of one state gives nothing to what it made.
    #[must_use]
    pub fn passed_on(&self, id: TurnId, task: &Item, now: Timestamp) -> Option<Self> {
        if self.reach != Reach::AllTheWay {
            return None;
        }
        Some(Self {
            id,
            send_id: self.send_id,
            item_id: task.id,
            reach: self.reach,
            goal: goal_for(task),
            line: self.line.clone(),
            opened_by: self.opened_by,
            source: self.source,
            opened_at: now,
            ended: None,
            redone: None,
            failed_runs: 0,
            watch: None,
        })
    }

    /// Whether `stage` is at this turn's goal or past it, so there is nothing left for an agent to do: the goal is a
    /// stage and `stage` reaches it. Never for a turn to done, which closes the item.
    pub fn goal_met_by(&self, stage: Stage) -> bool {
        self.goal.stage().is_some_and(|goal| stage >= goal)
    }

    /// This turn handed back by the run of `by` at `now`.
    #[must_use]
    pub fn handed_back(&self, by: UserId, now: Timestamp) -> Self {
        Self {
            ended: Some(Ended {
                end: TurnEnd::HandedBack,
                at: now,
                by: Some(by),
            }),
            ..self.clone()
        }
    }

    /// Whether the person may ask for changes to this turn: it ended as reached and isn't redone yet.
    pub fn is_redoable(&self) -> bool {
        self.redone.is_none() && self.ended.is_some_and(|ended| ended.end == TurnEnd::Reached)
    }

    /// This turn marked redone by `by` at `now`.
    #[must_use]
    pub fn redone_by(&self, by: UserId, now: Timestamp) -> Self {
        Self {
            redone: Some(Redone { at: now, by: Some(by) }),
            ..self.clone()
        }
    }

    /// The turn that opens when the person asks for changes to this one: the same reach and goal, with the person's
    /// `line`, opened by `by` as a go-ahead.
    #[must_use]
    pub fn redo(&self, id: TurnId, line: TurnLine, by: UserId, now: Timestamp) -> Self {
        Self {
            id,
            send_id: id,
            item_id: self.item_id,
            reach: self.reach,
            goal: self.goal,
            line: Some(line),
            opened_by: Some(by),
            source: TurnSource::GoAhead,
            opened_at: now,
            ended: None,
            redone: None,
            failed_runs: 0,
            watch: None,
        }
    }

    /// This turn taken back by `by` at `now`.
    #[must_use]
    pub fn take_back(&self, by: UserId, now: Timestamp) -> Self {
        Self {
            ended: Some(Ended {
                end: TurnEnd::TakenBack,
                at: now,
                by: Some(by),
            }),
            ..self.clone()
        }
    }
}

/// The stable state a turn opened on `item` goes to: a note as written to with context, a note with context to
/// defined (it goes on by becoming tasks), a task as written or with context to defined, and a defined task to done.
pub const fn goal_for(item: &Item) -> Goal {
    match (item.kind, item.stage) {
        (Kind::Note, Stage::AsWritten) => Goal::WithContext,
        (Kind::Note, _) | (Kind::Task, Stage::AsWritten | Stage::WithContext) => Goal::Defined,
        (Kind::Task, Stage::Defined) => Goal::Done,
        // No turn opens on a reminder (`send_to_agent` refuses it), so this is never used; it keeps the match total.
        (Kind::Reminder, _) => Goal::WithContext,
    }
}

/// The goals a person may send an open `item` to, [`goal_for`] first: also `defined` for a note as written, which
/// the agent turns straight into a defined task (the person has seen enough to skip the stop at with context).
/// All the way opens a note as written at `defined` whichever it asks for ([`pick_goal`]).
/// Empty for a reminder, which no turn opens on. A closed item has none either, but this rule can't see that from
/// the item's kind and stage alone; the callers (`send_to_agent`, the item response) check it first.
pub fn goal_choices(item: &Item) -> Vec<Goal> {
    if item.kind == Kind::Reminder {
        return Vec::new();
    }
    let mut choices = vec![goal_for(item)];
    if item.kind == Kind::Note && item.stage == Stage::AsWritten {
        choices.push(Goal::Defined);
    }
    choices
}

/// The goal of a turn a person opens on `item` with `reach`, asking for `requested` (`None` is [`goal_for`]).
///
/// A goal outside [`goal_choices`] is refused. With [`Reach::One`] the turn goes to the goal asked for. With
/// [`Reach::AllTheWay`] the stops on the way are passed anyway, so a note as written opens straight at `defined`, in
/// one run instead of two, whichever of its choices was asked for; any other item opens at [`goal_for`], its only
/// choice.
pub fn pick_goal(item: &Item, reach: Reach, requested: Option<Goal>) -> Result<Goal, ValidationError> {
    if requested.is_some_and(|goal| !goal_choices(item).contains(&goal)) {
        return Err(ValidationError::NotAllowed { field: Field::Goal });
    }
    Ok(match reach {
        Reach::AllTheWay if item.kind == Kind::Note && item.stage == Stage::AsWritten => Goal::Defined,
        Reach::AllTheWay => goal_for(item),
        Reach::One => requested.unwrap_or_else(|| goal_for(item)),
    })
}

/// Whether an agent has `item`: it is open, its heap is active, it has an open turn, and it doesn't wait for the
/// person. `open_questions` is how many open questions it has, `stuck` whether its open turn is stuck, and
/// `blocker_gone` whether its blocker is gone (see [`crate::question::waits_for_you`]).
pub const fn with_agent(
    item: &Item,
    heap: &Heap,
    open_questions: usize,
    has_open_turn: bool,
    stuck: bool,
    blocker_gone: bool,
) -> bool {
    has_open_turn && !stuck && !blocker_gone && !item.is_closed() && !heap.is_archived() && open_questions == 0
}

/// Where an item stands with the agents, for a list row and the list's agent filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentState {
    /// With an agent, and a run is live.
    Running,
    /// With an agent, and no run is live.
    Queued,
    /// With an agent, but the item is blocked: no run starts until it's unblocked.
    Blocked,
    /// An open turn that waits for the person: an open question or a blocker that is gone.
    Waits,
    /// With an agent, whose run ended by watching a pull request: not in the queue until the watch fires.
    Watching,
    /// An open turn whose runs keep failing.
    Stuck,
    /// No open turn.
    None,
}

/// The [`AgentState`] of a listed item. `with_agent` is [`with_agent`]'s answer and `running` whether the open turn
/// has a live run, `watching` whether it has a watch, and `blocked` whether the item is blocked. Stuck wins over
/// waits, and waits over watching, running, blocked and queued, so an item that waits for the person is never the
/// agent's.
pub const fn agent_state(
    has_open_turn: bool,
    stuck: bool,
    with_agent: bool,
    running: bool,
    watching: bool,
    blocked: bool,
) -> AgentState {
    if !has_open_turn {
        AgentState::None
    } else if stuck {
        AgentState::Stuck
    } else if !with_agent {
        AgentState::Waits
    } else if watching {
        AgentState::Watching
    } else if running {
        AgentState::Running
    } else if blocked {
        AgentState::Blocked
    } else {
        AgentState::Queued
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use googletest::prelude::*;
    use uuid::Uuid;

    use super::*;
    use crate::HeapId;
    use crate::Version;
    use crate::handle::{Handle, ItemKey};
    use crate::item::{ItemState, Need, NewItem, Title};
    use crate::text::Name;

    fn item(kind: Kind, stage: Stage) -> Item {
        let fields = NewItem {
            kind,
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
        let mut item = Item::new(
            ItemId::from_uuid(Uuid::from_u128(3)),
            HeapId::from_uuid(Uuid::from_u128(2)),
            ItemKey::parse("k3x9a").expect("valid"),
            fields,
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        );
        item.stage = stage;
        item
    }

    fn heap(archived: bool) -> Heap {
        Heap {
            id: HeapId::from_uuid(Uuid::from_u128(2)),
            team_id: crate::TeamId::from_uuid(Uuid::from_u128(1)),
            slug: Handle::parse("ops", Field::Slug).expect("valid"),
            name: Name::parse("Ops").expect("valid"),
            policy: crate::heap::HeapPolicy::default(),
            context: None,
            links: Vec::new(),
            tag_order: Vec::new(),
            agents_prepare: false,
            origin_id: None,
            archived_at: archived.then_some(Timestamp::EPOCH),
            parent_id: None,
            archived_with_id: None,
            version: Version::INITIAL,
        }
    }

    #[gtest]
    fn the_goal_is_the_next_stable_state() {
        expect_that!(goal_for(&item(Kind::Note, Stage::AsWritten)), eq(Goal::WithContext));
        expect_that!(goal_for(&item(Kind::Note, Stage::WithContext)), eq(Goal::Defined));
        expect_that!(goal_for(&item(Kind::Task, Stage::AsWritten)), eq(Goal::Defined));
        expect_that!(goal_for(&item(Kind::Task, Stage::WithContext)), eq(Goal::Defined));
        expect_that!(goal_for(&item(Kind::Task, Stage::Defined)), eq(Goal::Done));
        // Never used: no turn opens on a reminder.
        expect_that!(goal_for(&item(Kind::Reminder, Stage::AsWritten)), eq(Goal::WithContext));
    }

    #[gtest]
    fn a_note_as_written_may_also_go_straight_to_defined() {
        expect_that!(
            goal_choices(&item(Kind::Note, Stage::AsWritten)),
            elements_are![eq(&Goal::WithContext), eq(&Goal::Defined)]
        );
        expect_that!(
            goal_choices(&item(Kind::Note, Stage::WithContext)),
            elements_are![eq(&Goal::Defined)]
        );
        expect_that!(
            goal_choices(&item(Kind::Task, Stage::AsWritten)),
            elements_are![eq(&Goal::Defined)]
        );
        expect_that!(
            goal_choices(&item(Kind::Task, Stage::WithContext)),
            elements_are![eq(&Goal::Defined)]
        );
        expect_that!(
            goal_choices(&item(Kind::Task, Stage::Defined)),
            elements_are![eq(&Goal::Done)]
        );
        expect_that!(goal_choices(&item(Kind::Reminder, Stage::AsWritten)), is_empty());
    }

    #[gtest]
    fn no_goal_asked_means_the_default_for_one_turn() {
        let note = item(Kind::Note, Stage::AsWritten);

        expect_that!(pick_goal(&note, Reach::One, None), ok(eq(&Goal::WithContext)));
    }

    #[gtest]
    fn all_the_way_opens_a_note_as_written_at_defined() {
        let note = item(Kind::Note, Stage::AsWritten);

        expect_that!(pick_goal(&note, Reach::AllTheWay, None), ok(eq(&Goal::Defined)));
    }

    #[gtest]
    fn all_the_way_opens_any_other_item_at_its_default_goal() {
        let with_context = item(Kind::Note, Stage::WithContext);
        let task = item(Kind::Task, Stage::Defined);

        expect_that!(pick_goal(&with_context, Reach::AllTheWay, None), ok(eq(&Goal::Defined)));
        expect_that!(pick_goal(&task, Reach::AllTheWay, None), ok(eq(&Goal::Done)));
    }

    #[gtest]
    fn the_default_goal_may_be_asked_with_either_reach() {
        let note = item(Kind::Note, Stage::WithContext);

        expect_that!(
            pick_goal(&note, Reach::One, Some(Goal::Defined)),
            ok(eq(&Goal::Defined))
        );
        expect_that!(
            pick_goal(&note, Reach::AllTheWay, Some(Goal::Defined)),
            ok(eq(&Goal::Defined))
        );
    }

    #[gtest]
    fn a_note_as_written_asked_for_either_goal_opens_at_defined_all_the_way() {
        let note = item(Kind::Note, Stage::AsWritten);

        expect_that!(
            pick_goal(&note, Reach::One, Some(Goal::Defined)),
            ok(eq(&Goal::Defined))
        );
        expect_that!(
            pick_goal(&note, Reach::AllTheWay, Some(Goal::Defined)),
            ok(eq(&Goal::Defined))
        );
        expect_that!(
            pick_goal(&note, Reach::AllTheWay, Some(Goal::WithContext)),
            ok(eq(&Goal::Defined))
        );
    }

    #[gtest]
    fn a_goal_outside_the_choices_is_refused() {
        let with_context = item(Kind::Note, Stage::WithContext);
        let task = item(Kind::Task, Stage::AsWritten);

        expect_that!(
            pick_goal(&with_context, Reach::One, Some(Goal::WithContext)),
            err(eq(&ValidationError::NotAllowed { field: Field::Goal }))
        );
        expect_that!(
            pick_goal(&task, Reach::One, Some(Goal::Done)),
            err(eq(&ValidationError::NotAllowed { field: Field::Goal }))
        );
    }

    #[gtest]
    fn an_opened_turn_stores_the_goal_it_is_given() {
        let note = item(Kind::Note, Stage::AsWritten);

        let turn = Turn::open(
            TurnId::from_uuid(Uuid::from_u128(40)),
            &note,
            Reach::One,
            Goal::Defined,
            None,
            TurnSource::GoAhead,
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        );

        expect_that!(turn.goal, eq(Goal::Defined));
    }

    #[gtest]
    fn a_line_is_trimmed_blank_means_none_and_is_bounded() {
        expect_that!(TurnLine::parse(" \n "), ok(none()));
        expect_that!(
            TurnLine::parse("  use the new CA\nplease ").map(|line| line.map(|line| line.as_str().to_owned())),
            ok(some(eq("use the new CA\nplease")))
        );
        expect_that!(TurnLine::parse(&"x".repeat(2_000)), ok(some(anything())));
        expect_that!(
            TurnLine::parse(&"x".repeat(2_001)),
            err(eq(&ValidationError::TooLong {
                field: Field::Line,
                max: 2_000
            }))
        );
    }

    #[gtest]
    fn an_agent_has_an_open_item_with_a_turn_that_does_not_wait() {
        let open = item(Kind::Note, Stage::AsWritten);
        expect_that!(with_agent(&open, &heap(false), 0, true, false, false), eq(true));
        expect_that!(with_agent(&open, &heap(false), 0, false, false, false), eq(false));
        expect_that!(with_agent(&open, &heap(false), 1, true, false, false), eq(false));
        expect_that!(with_agent(&open, &heap(true), 0, true, false, false), eq(false));
        // A stuck turn waits for the person.
        expect_that!(with_agent(&open, &heap(false), 0, true, true, false), eq(false));
        // So does an item whose blocker is gone.
        expect_that!(with_agent(&open, &heap(false), 0, true, false, true), eq(false));
        let mut closed = open;
        closed.state = ItemState::Done {
            closed_at: Timestamp::EPOCH,
            closed_by: None,
        };
        expect_that!(with_agent(&closed, &heap(false), 0, true, false, false), eq(false));
    }

    #[gtest]
    fn the_agent_state_splits_with_agent_by_a_live_run() {
        expect_that!(
            agent_state(false, false, false, false, false, false),
            eq(AgentState::None)
        );
        expect_that!(
            agent_state(true, true, false, false, false, false),
            eq(AgentState::Stuck)
        );
        expect_that!(
            agent_state(true, false, true, true, false, false),
            eq(AgentState::Running)
        );
        expect_that!(
            agent_state(true, false, true, false, false, false),
            eq(AgentState::Queued)
        );
        expect_that!(
            agent_state(true, false, false, false, false, false),
            eq(AgentState::Waits)
        );
        // An item that waits for the person isn't the agent's even with a live run.
        expect_that!(
            agent_state(true, false, false, true, false, false),
            eq(AgentState::Waits)
        );
        // A watch is the agent's, but not running or queued; a question still wins.
        expect_that!(
            agent_state(true, false, true, false, true, false),
            eq(AgentState::Watching)
        );
        expect_that!(
            agent_state(true, false, false, false, true, false),
            eq(AgentState::Waits)
        );
        // A blocked item with a turn is the agent's, but a live run still shows as running.
        expect_that!(
            agent_state(true, false, true, false, false, true),
            eq(AgentState::Blocked)
        );
        expect_that!(
            agent_state(true, false, true, true, false, true),
            eq(AgentState::Running)
        );
    }

    #[gtest]
    fn a_turn_goes_to_its_goal_or_all_the_way_to_done() {
        let note = item(Kind::Note, Stage::AsWritten);
        let one = Turn::open(
            TurnId::from_uuid(Uuid::from_u128(42)),
            &note,
            Reach::One,
            Goal::WithContext,
            None,
            TurnSource::GoAhead,
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        );
        expect_that!(one.going_to(), eq(Goal::WithContext));
        expect_that!(all_the_way(&note).going_to(), eq(Goal::Done));
    }

    fn all_the_way(note: &Item) -> Turn {
        let mut turn = Turn::open(
            TurnId::from_uuid(Uuid::from_u128(40)),
            note,
            Reach::AllTheWay,
            goal_for(note),
            TurnLine::parse("Use the new CA.").expect("valid"),
            TurnSource::GoAhead,
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        );
        turn.failed_runs = 2;
        turn
    }

    #[gtest]
    fn a_turn_sent_all_the_way_is_followed_by_one_to_the_next_state() {
        // Arrange
        let reached_item = item(Kind::Note, Stage::WithContext);
        let turn = all_the_way(&item(Kind::Note, Stage::AsWritten));
        let id = TurnId::from_uuid(Uuid::from_u128(41));
        let now = Timestamp::EPOCH;

        // Act
        let next = turn.follow_on(id, &reached_item, now);

        // Assert
        expect_that!(
            next,
            some(eq(&Turn {
                id,
                send_id: turn.send_id,
                item_id: turn.item_id,
                reach: Reach::AllTheWay,
                goal: Goal::Defined,
                line: turn.line.clone(),
                opened_by: turn.opened_by,
                source: TurnSource::GoAhead,
                opened_at: now,
                ended: None,
                redone: None,
                failed_runs: 0,
                watch: None,
            }))
        );
    }

    #[gtest]
    fn the_follow_on_of_a_defined_task_goes_to_done() {
        let turn = all_the_way(&item(Kind::Task, Stage::WithContext));
        let next = turn.follow_on(
            TurnId::from_uuid(Uuid::from_u128(41)),
            &item(Kind::Task, Stage::Defined),
            Timestamp::EPOCH,
        );
        expect_that!(next.map(|next| next.goal), some(eq(Goal::Done)));
    }

    #[gtest]
    fn the_follow_on_goes_where_the_item_is_when_the_person_went_past_the_goal() {
        let turn = all_the_way(&item(Kind::Note, Stage::AsWritten));
        let next = turn.follow_on(
            TurnId::from_uuid(Uuid::from_u128(41)),
            &item(Kind::Task, Stage::Defined),
            Timestamp::EPOCH,
        );
        expect_that!(turn.goal, eq(Goal::WithContext));
        expect_that!(next.map(|next| next.goal), some(eq(Goal::Done)));
    }

    #[gtest]
    fn a_turn_of_one_state_a_turn_to_done_and_a_reminder_have_no_follow_on() {
        let id = TurnId::from_uuid(Uuid::from_u128(41));
        let note = item(Kind::Note, Stage::WithContext);
        let mut one = all_the_way(&note);
        one.reach = Reach::One;
        expect_that!(one.follow_on(id, &note, Timestamp::EPOCH), none());

        let mut to_done = all_the_way(&note);
        to_done.goal = Goal::Done;
        expect_that!(to_done.follow_on(id, &note, Timestamp::EPOCH), none());

        let turn = all_the_way(&note);
        let reminder = item(Kind::Reminder, Stage::AsWritten);
        expect_that!(turn.follow_on(id, &reminder, Timestamp::EPOCH), none());
    }

    #[gtest]
    fn a_note_sent_all_the_way_passes_its_turn_on_to_a_defined_task_split_from_it() {
        // Arrange
        let turn = all_the_way(&item(Kind::Note, Stage::WithContext));
        let task = Item {
            id: ItemId::from_uuid(Uuid::from_u128(7)),
            ..item(Kind::Task, Stage::Defined)
        };
        let id = TurnId::from_uuid(Uuid::from_u128(41));
        let now = Timestamp::EPOCH;

        // Act
        let passed = turn.passed_on(id, &task, now);

        // Assert
        expect_that!(
            passed,
            some(eq(&Turn {
                id,
                send_id: turn.send_id,
                item_id: task.id,
                reach: Reach::AllTheWay,
                goal: Goal::Done,
                line: turn.line.clone(),
                opened_by: turn.opened_by,
                source: turn.source,
                opened_at: now,
                ended: None,
                redone: None,
                failed_runs: 0,
                watch: None,
            }))
        );
    }

    #[gtest]
    fn a_turn_of_one_state_passes_nothing_on() {
        let mut one = all_the_way(&item(Kind::Note, Stage::WithContext));
        one.reach = Reach::One;
        let task = item(Kind::Task, Stage::Defined);
        expect_that!(
            one.passed_on(TurnId::from_uuid(Uuid::from_u128(41)), &task, Timestamp::EPOCH),
            none()
        );
    }

    #[gtest]
    fn taking_a_turn_back_ends_it() {
        let note = item(Kind::Note, Stage::AsWritten);
        let user = UserId::from_uuid(Uuid::from_u128(10));
        let turn = Turn::open(
            TurnId::from_uuid(Uuid::from_u128(40)),
            &note,
            Reach::One,
            goal_for(&note),
            None,
            TurnSource::GoAhead,
            user,
            Timestamp::EPOCH,
        );
        expect_that!(turn.is_open(), eq(true));

        let ended = turn.take_back(user, Timestamp::EPOCH);

        expect_that!(ended.is_open(), eq(false));
        expect_that!(ended.ended.map(|ended| ended.end), some(eq(TurnEnd::TakenBack)));
        expect_that!(ended.goal, eq(Goal::WithContext));
    }

    fn reached_turn(note: &Item) -> Turn {
        let user = UserId::from_uuid(Uuid::from_u128(10));
        Turn::open(
            TurnId::from_uuid(Uuid::from_u128(40)),
            note,
            Reach::AllTheWay,
            goal_for(note),
            None,
            TurnSource::Prepare,
            user,
            Timestamp::EPOCH,
        )
        .reached(user, Timestamp::EPOCH)
    }

    #[gtest]
    fn a_redo_opens_a_turn_to_the_same_goal_and_reach_with_the_line() {
        let note = item(Kind::Note, Stage::AsWritten);
        let turn = reached_turn(&note);
        let person = UserId::from_uuid(Uuid::from_u128(11));
        let line = TurnLine::parse("Use the new CA.").expect("valid").expect("given");

        let next = turn.redo(
            TurnId::from_uuid(Uuid::from_u128(41)),
            line.clone(),
            person,
            Timestamp::EPOCH,
        );
        let redone = turn.redone_by(person, Timestamp::EPOCH);

        expect_that!(next.send_id, eq(next.id));
        expect_that!(next.send_id, not(eq(turn.send_id)));
        expect_that!(next.goal, eq(Goal::WithContext));
        expect_that!(next.reach, eq(Reach::AllTheWay));
        expect_that!(next.line, some(eq(&line)));
        expect_that!(next.source, eq(TurnSource::GoAhead));
        expect_that!(next.opened_by, some(eq(person)));
        expect_that!(next.is_open(), eq(true));
        expect_that!(redone.is_redoable(), eq(false));
        expect_that!(redone.redone.and_then(|r| r.by), some(eq(person)));
    }

    #[gtest]
    fn only_a_reached_turn_that_is_not_redone_can_be_redone() {
        let note = item(Kind::Note, Stage::AsWritten);
        let reached = reached_turn(&note);
        let person = UserId::from_uuid(Uuid::from_u128(11));
        let taken_back = Turn {
            ended: Some(Ended {
                end: TurnEnd::TakenBack,
                at: Timestamp::EPOCH,
                by: Some(person),
            }),
            ..reached.clone()
        };
        let open = Turn {
            ended: None,
            ..reached.clone()
        };

        expect_that!(check_redo(&note, Some(&reached)), ok(eq(&reached)));
        let nothing = RedoError::Turn(TurnError::NothingToRedo { item_id: note.id });
        expect_that!(check_redo(&note, Some(&taken_back)), err(eq(nothing)));
        expect_that!(check_redo(&note, Some(&open)), err(eq(nothing)));
        expect_that!(check_redo(&note, None), err(eq(nothing)));
        expect_that!(
            check_redo(&note, Some(&reached.redone_by(person, Timestamp::EPOCH))),
            err(eq(nothing))
        );
        let reminder = item(Kind::Reminder, Stage::AsWritten);
        expect_that!(
            check_redo(&reminder, Some(&reached)),
            err(eq(RedoError::Turn(TurnError::NothingToRedo { item_id: reminder.id })))
        );
    }

    #[gtest]
    fn a_closed_item_is_not_redone() {
        let mut closed = item(Kind::Note, Stage::AsWritten);
        closed.state = ItemState::Done {
            closed_at: Timestamp::EPOCH,
            closed_by: None,
        };
        let reached = reached_turn(&closed);
        expect_that!(
            check_redo(&closed, Some(&reached)),
            err(eq(RedoError::Item(ItemError::Closed { item_id: closed.id })))
        );
    }

    #[gtest]
    fn a_blocked_item_is_redone() {
        let mut blocked = item(Kind::Note, Stage::AsWritten);
        blocked.state = ItemState::Blocked {
            by: Some(ItemId::from_uuid(Uuid::from_u128(99))),
            reason: None,
        };
        let reached = reached_turn(&blocked);
        expect_that!(check_redo(&blocked, Some(&reached)), ok(anything()));
    }

    #[gtest]
    fn a_redo_goes_back_to_the_stage_the_first_run_started_at() {
        let task = item(Kind::Task, Stage::Defined);
        let mut run = Run::start(
            crate::RunId::from_uuid(Uuid::from_u128(50)),
            &item(Kind::Task, Stage::AsWritten),
            TurnId::from_uuid(Uuid::from_u128(40)),
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        );
        run.from_stage = Stage::AsWritten;

        expect_that!(redo_stage(&task, Some(&run)), eq(Stage::AsWritten));
        expect_that!(redo_stage(&task, None), eq(Stage::Defined));
    }
}

#[cfg(test)]
mod run_tests {
    use std::collections::{BTreeMap, BTreeSet};

    use googletest::prelude::*;
    use uuid::Uuid;

    use super::*;
    use crate::HeapId;
    use crate::handle::ItemKey;
    use crate::item::{Need, NewItem, Title};

    fn note() -> Item {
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

    fn open_turn() -> Turn {
        Turn::open(
            TurnId::from_uuid(Uuid::from_u128(40)),
            &note(),
            Reach::One,
            goal_for(&note()),
            None,
            TurnSource::GoAhead,
            UserId::from_uuid(Uuid::from_u128(10)),
            Timestamp::EPOCH,
        )
    }

    #[gtest]
    fn a_turn_is_stuck_after_three_failed_runs_in_a_row() {
        let mut turn = open_turn();

        turn.failed_runs = 2;
        expect_that!(turn.is_stuck(), eq(false));
        turn.failed_runs = 3;
        expect_that!(turn.is_stuck(), eq(true));
        // An ended turn isn't stuck, whatever it failed before.
        expect_that!(
            turn.take_back(UserId::from_uuid(Uuid::from_u128(10)), Timestamp::EPOCH)
                .is_stuck(),
            eq(false)
        );
    }

    #[gtest]
    fn an_open_turn_is_held_by_another_unless_the_user_opened_it_or_nobody_did() {
        let ada = UserId::from_uuid(Uuid::from_u128(10));
        let ben = UserId::from_uuid(Uuid::from_u128(11));
        let mut turn = open_turn();

        expect_that!(turn.is_held_by_another(ben), eq(true));
        expect_that!(turn.is_held_by_another(ada), eq(false));
        turn.opened_by = None;
        expect_that!(turn.is_held_by_another(ben), eq(false));
        // An ended turn is held by nobody.
        expect_that!(
            open_turn().take_back(ada, Timestamp::EPOCH).is_held_by_another(ben),
            eq(false)
        );
    }

    #[gtest]
    fn a_turn_was_held_by_another_since_a_time_if_someone_else_had_it_open_then_or_after() {
        let ada = UserId::from_uuid(Uuid::from_u128(10));
        let ben = UserId::from_uuid(Uuid::from_u128(11));
        let start = Timestamp::EPOCH;
        let later = start.checked_add(crate::Duration::from_minutes(1)).expect("in range");

        expect_that!(open_turn().was_held_by_another_since(Some(ben), later), eq(true));
        expect_that!(open_turn().was_held_by_another_since(Some(ada), start), eq(false));
        let ended = open_turn().take_back(ada, later);
        expect_that!(ended.was_held_by_another_since(Some(ben), later), eq(true));
        expect_that!(ended.was_held_by_another_since(Some(ben), start), eq(true));
        let ended_before = open_turn().take_back(ada, start);
        expect_that!(ended_before.was_held_by_another_since(Some(ben), later), eq(false));
        let mut untraced = open_turn();
        untraced.opened_by = None;
        expect_that!(untraced.was_held_by_another_since(Some(ben), start), eq(true));
    }

    #[gtest]
    fn reaching_the_goal_ends_the_turn() {
        let ended = open_turn().reached(UserId::from_uuid(Uuid::from_u128(10)), Timestamp::EPOCH);

        expect_that!(ended.is_open(), eq(false));
        expect_that!(ended.ended.map(|ended| ended.end), some(eq(TurnEnd::Reached)));
    }

    #[gtest]
    fn a_goal_is_met_by_its_stage_or_past_it_and_done_never() {
        let mut turn = open_turn();
        turn.goal = Goal::WithContext;
        expect_that!(turn.goal_met_by(Stage::AsWritten), eq(false));
        expect_that!(turn.goal_met_by(Stage::WithContext), eq(true));
        expect_that!(turn.goal_met_by(Stage::Defined), eq(true));
        turn.goal = Goal::Defined;
        expect_that!(turn.goal_met_by(Stage::WithContext), eq(false));
        expect_that!(turn.goal_met_by(Stage::Defined), eq(true));
        turn.goal = Goal::Done;
        expect_that!(turn.goal_met_by(Stage::Defined), eq(false));
    }

    #[gtest]
    fn handing_a_turn_back_ends_it() {
        let ended = open_turn().handed_back(UserId::from_uuid(Uuid::from_u128(10)), Timestamp::EPOCH);

        expect_that!(ended.is_open(), eq(false));
        expect_that!(ended.ended.map(|ended| ended.end), some(eq(TurnEnd::HandedBack)));
    }

    #[gtest]
    fn a_goal_is_a_stage_except_done() {
        expect_that!(Goal::WithContext.stage(), some(eq(Stage::WithContext)));
        expect_that!(Goal::Defined.stage(), some(eq(Stage::Defined)));
        expect_that!(Goal::Done.stage(), none());
    }
}
