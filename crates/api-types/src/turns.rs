//! Turns: an item handed to an agent. The request type of the send endpoint, and the open turn an item carries. Both
//! endpoints answer with the whole item (`ItemDto`).

use domain::ValidationError;
use domain::turn::{AgentState, Goal, Reach, Turn, TurnEnd, TurnLine, TurnSource, Watch};
use domain::validation::Field;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::common::UserRefDto;

/// How far a turn is meant to go.
///
/// - `one`: to the next stable state (`goal`), then back to the person.
/// - `all_the_way`: on through the stable states until the work is done. Each turn goes to the next stable state, and
///   when a run reaches it the next turn opens at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Reach)]
pub enum ReachDto {
    One,
    AllTheWay,
    /// A reach this client doesn't know: one the server added later. Only read, never sent, so it isn't in the
    /// API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<Reach> for ReachDto {
    fn from(reach: Reach) -> Self {
        match reach {
            Reach::One => Self::One,
            Reach::AllTheWay => Self::AllTheWay,
        }
    }
}

impl TryFrom<ReachDto> for Reach {
    type Error = ValidationError;

    /// Fails on a reach this server doesn't know, which a request can carry.
    fn try_from(reach: ReachDto) -> Result<Self, Self::Error> {
        match reach {
            ReachDto::One => Ok(Self::One),
            ReachDto::AllTheWay => Ok(Self::AllTheWay),
            ReachDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::Reach }),
        }
    }
}

/// The stable state a turn goes to, fixed when it opens: a note as written goes to `with_context`, a note with
/// context and a task not yet defined go to `defined`, and a defined task goes to `done`. A person may also send a
/// note as written straight to `defined`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Goal)]
pub enum GoalDto {
    WithContext,
    Defined,
    Done,
    /// A goal this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<Goal> for GoalDto {
    fn from(goal: Goal) -> Self {
        match goal {
            Goal::WithContext => Self::WithContext,
            Goal::Defined => Self::Defined,
            Goal::Done => Self::Done,
        }
    }
}

impl TryFrom<GoalDto> for Goal {
    type Error = ValidationError;

    fn try_from(goal: GoalDto) -> Result<Self, Self::Error> {
        match goal {
            GoalDto::WithContext => Ok(Self::WithContext),
            GoalDto::Defined => Ok(Self::Defined),
            GoalDto::Done => Ok(Self::Done),
            GoalDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::Goal }),
        }
    }
}

impl GoalDto {
    /// The value as people read it: the domain's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::WithContext => Goal::WithContext.label(),
            Self::Defined => Goal::Defined.label(),
            Self::Done => Goal::Done.label(),
            Self::Unknown => "Unknown",
        }
    }
}

/// Where an item stands with the agents, for the list's `agent` filter.
///
/// - `running`: with an agent, and a run is live now.
/// - `queued`: with an agent, and no run is live.
/// - `blocked`: with an agent, but the item is blocked: no run starts until it's unblocked.
/// - `waits`: an open turn that waits for the person: an open question, or a blocker that is gone.
/// - `watching`: with an agent, whose run ended by watching a pull request; not in the queue until the watch fires.
/// - `stuck`: an open turn whose runs keep failing.
/// - `none`: no open turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = AgentState)]
pub enum AgentStateDto {
    Running,
    Queued,
    Blocked,
    Waits,
    Watching,
    Stuck,
    #[default]
    None,
    /// A state this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<AgentState> for AgentStateDto {
    fn from(state: AgentState) -> Self {
        match state {
            AgentState::Running => Self::Running,
            AgentState::Queued => Self::Queued,
            AgentState::Blocked => Self::Blocked,
            AgentState::Waits => Self::Waits,
            AgentState::Watching => Self::Watching,
            AgentState::Stuck => Self::Stuck,
            AgentState::None => Self::None,
        }
    }
}

impl TryFrom<AgentStateDto> for AgentState {
    type Error = ValidationError;

    /// Fails on a state this server doesn't know, which a request can carry.
    fn try_from(state: AgentStateDto) -> Result<Self, Self::Error> {
        match state {
            AgentStateDto::Running => Ok(Self::Running),
            AgentStateDto::Queued => Ok(Self::Queued),
            AgentStateDto::Blocked => Ok(Self::Blocked),
            AgentStateDto::Waits => Ok(Self::Waits),
            AgentStateDto::Watching => Ok(Self::Watching),
            AgentStateDto::Stuck => Ok(Self::Stuck),
            AgentStateDto::None => Ok(Self::None),
            AgentStateDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::Agent }),
        }
    }
}

/// Why an item added to a heap that prepares was not sent to an agent.
///
/// - `heap_not_agents`: the adder's agent doesn't take work from the heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = NotSent)]
pub enum NotSentDto {
    HeapNotAgents,
    /// A reason this client doesn't know: one the server added later. Only read, never sent, so it isn't in the
    /// API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

const fn unknown_goal() -> GoalDto {
    GoalDto::Unknown
}

/// How a turn came to be opened.
///
/// - `go_ahead`: a person sent the item.
/// - `prepare`: the heap is set so agents prepare new items, and this one was added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = TurnSource)]
pub enum TurnSourceDto {
    GoAhead,
    Prepare,
    /// A source this client doesn't know: one the server added later. Only read, never sent, so it isn't in the
    /// API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<TurnSource> for TurnSourceDto {
    fn from(source: TurnSource) -> Self {
        match source {
            TurnSource::GoAhead => Self::GoAhead,
            TurnSource::Prepare => Self::Prepare,
        }
    }
}

/// An item's open turn: the item has been sent to an agent and not taken back.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Turn)]
pub struct TurnDto {
    pub reach: ReachDto,
    pub goal: GoalDto,
    /// Where the turn ends: `goal`, or `done` for a turn sent all the way.
    // Decoding tolerates an older server that doesn't send it (as unknown); every response of this server does, so
    // the schema says required.
    #[serde(default = "unknown_goal")]
    #[schema(required = true)]
    pub going_to: GoalDto,
    /// What the person told the agent: plain text, at most 2,000 characters; `null` when they said nothing.
    pub line: Option<String>,
    pub source: TurnSourceDto,
    /// UTC milliseconds.
    pub opened_at: i64,
    /// When the turn opened, in the client's time zone: the time today ("14:02"), else the date ("yesterday",
    /// "3 Nov"). Computed for the response, like the labels beside other times.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub opened_label: String,
    /// Who sent the item, or added the note in a heap that prepares them: the turn's holder, the person whose agent has
    /// the item. `null` when it can't be traced.
    pub opened_by: Option<UserRefDto>,
    /// Whether the turn's runs keep failing: 3 in a row failed. A stuck turn is not in the agents' queue, and its item
    /// waits for the person, who can retry or take it back.
    #[serde(default)]
    #[schema(required = true)]
    pub stuck: bool,
    /// How many of the turn's runs in a row failed.
    #[serde(default)]
    #[schema(required = true)]
    pub failed_runs: u32,
    /// Why the latest failed run failed, when the turn is stuck; otherwise `null`.
    #[serde(default)]
    #[schema(required = true)]
    pub stuck_reason: Option<String>,
    /// How many runs the turn has had.
    #[serde(default)]
    #[schema(required = true)]
    pub runs: u32,
    /// The pull request the turn waits on, set by a run that ended by watching it; `null` when it watches nothing.
    #[serde(default)]
    #[schema(required = true)]
    pub watch: Option<TurnWatchDto>,
}

/// How a turn ended.
///
/// - `taken_back`: someone took it back, or it was taken back for them (the heap was archived or left the holder's
///   agent heaps, the holder lost access); `ended_by` says who.
/// - `reached`: the turn's goal was reached.
/// - `handed_back`: a run found nothing to do for the goal and gave the turn back to the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = TurnEnd)]
pub enum TurnEndDto {
    TakenBack,
    Reached,
    HandedBack,
    /// An end this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<TurnEnd> for TurnEndDto {
    fn from(end: TurnEnd) -> Self {
        match end {
            TurnEnd::TakenBack => Self::TakenBack,
            TurnEnd::Reached => Self::Reached,
            TurnEnd::HandedBack => Self::HandedBack,
        }
    }
}

/// A turn of an item, open or ended, as the item's list of turns shows it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemTurn)]
pub struct ItemTurnDto {
    pub reach: ReachDto,
    pub goal: GoalDto,
    /// UTC milliseconds: when the turn opened.
    pub opened_at: i64,
    /// When the turn opened, as the time today or the date ("14:02", "3 Nov").
    pub opened_label: String,
    /// Who held the turn, the person whose agent had the item: its opener. `null` when it can't be traced.
    pub held_by: Option<UserRefDto>,
    /// How the turn ended. `null` while it is open.
    pub end: Option<TurnEndDto>,
    /// UTC milliseconds: when the turn ended. `null` while it is open.
    pub ended_at: Option<i64>,
    /// When the turn ended, as the time today or the date ("14:02", "3 Nov"). `null` while it is open.
    pub ended_label: Option<String>,
    /// Who ended the turn. `null` while it is open, and when it can't be traced.
    pub ended_by: Option<UserRefDto>,
}

/// A pull request an open turn waits on. It comes back to the agent on a new comment, a failed check, a merge
/// conflict, a merge or a close.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TurnWatch)]
pub struct TurnWatchDto {
    /// The pull request's address.
    pub url: String,
    /// The pull request's number, from its address: 276 for `…/pull/276`.
    pub number: u64,
    /// UTC milliseconds: when the watch began.
    pub since: i64,
    /// When the watch began, in the client's time zone, as `opened_label` says it.
    pub since_label: String,
}

impl TurnDto {
    /// The open `turn`, with the user who opened it if the caller knows them, `opened_label` for when it opened, how
    /// many `runs` it has had, when it is stuck, why (`stuck_reason`), and `watch_label` for when its watch began.
    pub fn new(
        turn: &Turn,
        opened_by: Option<UserRefDto>,
        opened_label: String,
        runs: u32,
        stuck_reason: Option<String>,
        watch_label: impl FnOnce(&Watch) -> String,
    ) -> Self {
        Self {
            reach: turn.reach.into(),
            goal: turn.goal.into(),
            going_to: turn.going_to().into(),
            line: turn.line.as_ref().map(|line| line.as_str().to_owned()),
            source: turn.source.into(),
            opened_at: turn.opened_at.as_millis(),
            opened_label,
            opened_by,
            stuck: turn.is_stuck(),
            failed_runs: turn.failed_runs,
            stuck_reason: if turn.is_stuck() { stuck_reason } else { None },
            runs,
            watch: turn.watch.as_ref().map(|watch| TurnWatchDto {
                url: watch.url.as_str().to_owned(),
                number: watch.url.number(),
                since: watch.since.as_millis(),
                since_label: watch_label(watch),
            }),
        }
    }
}

/// Asks for changes to the work an agent brought to a stable state short of done.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = RedoTurnRequest)]
pub struct RedoTurnDto {
    /// What is wrong: plain text, 1 to 2,000 characters, line breaks allowed. Required.
    pub line: String,
    /// Add the item's heap to your agent's heaps if it isn't one, in the same request. Without it changes asked in
    /// such a heap are `heap_not_agents`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accept_heap: bool,
    /// The item's `changed_at` as the client read it, UTC milliseconds. If someone other than the caller changed the item
    /// (a comment, a step, an edit: any entry of its history) after that time, the request is `item_changed`, and its
    /// `hint` is the item's `changed_at` now. Absent or `null`: no check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
}

impl RedoTurnDto {
    /// The line. Fails when it is blank or too long.
    pub fn to_line(&self) -> Result<TurnLine, ValidationError> {
        TurnLine::parse(&self.line)?.ok_or(ValidationError::Empty { field: Field::Line })
    }
}

/// Sends an item to an agent.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = SendToAgentRequest)]
pub struct SendToAgentDto {
    pub reach: ReachDto,
    /// Where the turn goes to. Absent or `null` means the item's `next_goal`. Otherwise one of the item's
    /// `goal_choices`: with reach `one` the turn goes to it; with `all_the_way` a note as written opens at `defined`
    /// whichever goal it names, and any other item at its `next_goal`. A goal the item can't be sent to is
    /// `field_not_allowed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalDto>,
    /// Something to tell the agent: plain text, at most 2,000 characters, line breaks allowed; blank or `null` means
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Add the item's heap to your agent's heaps if it isn't one, in the same request. Without it a send in such a
    /// heap is `heap_not_agents`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accept_heap: bool,
    /// The item's `changed_at` as the client read it, UTC milliseconds. If someone other than the caller changed the item
    /// (a comment, a step, an edit: any entry of its history) after that time, the request is `item_changed`, and its
    /// `hint` is the item's `changed_at` now. Absent or `null`: no check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
}

impl SendToAgentDto {
    /// The reach, the requested goal, the line and `accept_heap`. Fails on a reach or goal this server doesn't know,
    /// and on a line that is too long.
    pub fn to_turn_fields(&self) -> Result<(Reach, Option<Goal>, Option<TurnLine>, bool), ValidationError> {
        let line = self.line.as_deref().map(TurnLine::parse).transpose()?.flatten();
        let goal = self.goal.map(Goal::try_from).transpose()?;
        Ok((Reach::try_from(self.reach)?, goal, line, self.accept_heap))
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn a_goal_this_server_does_not_know_is_a_value_unknown_error() -> googletest::Result<()> {
        let dto: SendToAgentDto = serde_json::from_value(serde_json::json!({ "reach": "one", "goal": "far" }))?;

        expect_that!(
            dto.to_turn_fields(),
            err(eq(&ValidationError::ValueUnknown { field: Field::Goal }))
        );
        Ok(())
    }

    #[gtest]
    fn a_known_goal_and_a_missing_one_are_passed_on() -> googletest::Result<()> {
        let with: SendToAgentDto = serde_json::from_value(serde_json::json!({ "reach": "one", "goal": "defined" }))?;
        let without: SendToAgentDto = serde_json::from_value(serde_json::json!({ "reach": "one" }))?;

        expect_that!(
            with.to_turn_fields().map(|fields| fields.1),
            ok(some(eq(&Goal::Defined)))
        );
        expect_that!(without.to_turn_fields().map(|fields| fields.1), ok(none()));
        Ok(())
    }
}
