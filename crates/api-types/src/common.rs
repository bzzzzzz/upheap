//! Response and request types shared by several resources, and their conversions from domain types.
//!
//! These are separate from domain types even where fields match, because the API changes for different reasons.

use domain::due::ClosedGroup;
use domain::heap::Heap;
use domain::item::{BlockerGone, Due, ItemSummary, Kind, Need, PlacementDirection, Size, Stage, StateKind};
use domain::permission::{ItemAction, QuestionAction, StepAction};
use domain::question::{QuestionKind, QuestionState};
use domain::ranking::{Contributor, Factor, Gap, HeldBack};
use domain::step::{Step, StepProgress, StepState};
use domain::tag::Tag;
use domain::team::Role;
use domain::user::User;
use domain::validation::Field;
use domain::{Timestamp, ValidationError};
use jiff::tz::TimeZone;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::comments::CommentDto;
use crate::documents::DocumentDto;
use crate::tags::TagColorDto;
use crate::turns::{AgentStateDto, GoalDto, ItemTurnDto, NotSentDto, TurnDto};
use crate::work::ItemRunDto;

/// Effort or impact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = Size)]
pub enum SizeDto {
    S,
    M,
    L,
    Xl,
}

impl From<Size> for SizeDto {
    fn from(size: Size) -> Self {
        match size {
            Size::S => Self::S,
            Size::M => Self::M,
            Size::L => Self::L,
            Size::Xl => Self::Xl,
        }
    }
}

impl From<SizeDto> for Size {
    fn from(size: SizeDto) -> Self {
        match size {
            SizeDto::S => Self::S,
            SizeDto::M => Self::M,
            SizeDto::L => Self::L,
            SizeDto::Xl => Self::Xl,
        }
    }
}

impl SizeDto {
    /// The value as people read it: the domain's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::S => Size::S.label(),
            Self::M => Size::M.label(),
            Self::L => Size::L.label(),
            Self::Xl => Size::Xl.label(),
        }
    }
}

/// How much an item is needed: what happens if it never gets done, from least to most.
///
/// - `idea`: kept so it isn't forgotten; nothing is lost if it never happens.
/// - `nice_to_have`: wanted, but nobody is waiting for it.
/// - `expected`: someone is counting on it; skipping it lets them down.
/// - `critical`: it has to happen; skipping it does real damage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Need)]
pub enum NeedDto {
    Idea,
    NiceToHave,
    Expected,
    Critical,
}

impl From<Need> for NeedDto {
    fn from(need: Need) -> Self {
        match need {
            Need::Idea => Self::Idea,
            Need::NiceToHave => Self::NiceToHave,
            Need::Expected => Self::Expected,
            Need::Critical => Self::Critical,
        }
    }
}

impl From<NeedDto> for Need {
    fn from(need: NeedDto) -> Self {
        match need {
            NeedDto::Idea => Self::Idea,
            NeedDto::NiceToHave => Self::NiceToHave,
            NeedDto::Expected => Self::Expected,
            NeedDto::Critical => Self::Critical,
        }
    }
}

impl NeedDto {
    /// The value as people read it: the domain's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idea => Need::Idea.label(),
            Self::NiceToHave => Need::NiceToHave.label(),
            Self::Expected => Need::Expected.label(),
            Self::Critical => Need::Critical.label(),
        }
    }
}

/// What an item is. A note or a reminder becomes a task in place; a task never goes back, and a note and a reminder
/// never become each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Kind)]
pub enum KindDto {
    Note,
    Task,
    /// An item with a date. Before the date it is out of the ranked list, the agents' queue and the counts; from the
    /// date on it is an ordinary open item.
    Reminder,
    /// A kind this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<Kind> for KindDto {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Note => Self::Note,
            Kind::Task => Self::Task,
            Kind::Reminder => Self::Reminder,
        }
    }
}

impl TryFrom<KindDto> for Kind {
    type Error = ValidationError;

    /// Fails on a kind this server doesn't know, which a request can carry.
    fn try_from(kind: KindDto) -> Result<Self, Self::Error> {
        match kind {
            KindDto::Note => Ok(Self::Note),
            KindDto::Task => Ok(Self::Task),
            KindDto::Reminder => Ok(Self::Reminder),
            KindDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::Kind }),
        }
    }
}

impl KindDto {
    /// The value as people read it: the domain's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Note => Kind::Note.label(),
            Self::Task => Kind::Task.label(),
            Self::Reminder => Kind::Reminder.label(),
            Self::Unknown => "Unknown",
        }
    }
}

/// How far an item has been prepared, from least to most. Set by hand.
///
/// - `as_written`: just as it was put down.
/// - `with_context`: background has been added.
/// - `defined`: clear enough to start on. Only a task can be defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Stage)]
pub enum StageDto {
    AsWritten,
    WithContext,
    Defined,
    /// A stage this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<Stage> for StageDto {
    fn from(stage: Stage) -> Self {
        match stage {
            Stage::AsWritten => Self::AsWritten,
            Stage::WithContext => Self::WithContext,
            Stage::Defined => Self::Defined,
        }
    }
}

impl TryFrom<StageDto> for Stage {
    type Error = ValidationError;

    /// Fails on a stage this server doesn't know, which a request can carry.
    fn try_from(stage: StageDto) -> Result<Self, Self::Error> {
        match stage {
            StageDto::AsWritten => Ok(Self::AsWritten),
            StageDto::WithContext => Ok(Self::WithContext),
            StageDto::Defined => Ok(Self::Defined),
            StageDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::Stage }),
        }
    }
}

impl StageDto {
    /// The value as people read it: the domain's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::AsWritten => Stage::AsWritten.label(),
            Self::WithContext => Stage::WithContext.label(),
            Self::Defined => Stage::Defined.label(),
            Self::Unknown => "Unknown",
        }
    }
}

/// Item state. `done`, `wont_do` and `became` are closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ItemState)]
pub enum StateDto {
    Open,
    InProgress,
    Blocked,
    Done,
    WontDo,
    /// A note closed because it was split: the items made from it (`became` on the item) carry on. Set only by
    /// `POST …/became`, never by `PATCH`.
    Became,
    /// A state this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<StateKind> for StateDto {
    fn from(state: StateKind) -> Self {
        match state {
            StateKind::Open => Self::Open,
            StateKind::InProgress => Self::InProgress,
            StateKind::Blocked => Self::Blocked,
            StateKind::Done => Self::Done,
            StateKind::WontDo => Self::WontDo,
            StateKind::Became => Self::Became,
        }
    }
}

impl TryFrom<StateDto> for StateKind {
    type Error = ValidationError;

    /// Fails on a state this server doesn't know, which a request can carry.
    fn try_from(state: StateDto) -> Result<Self, Self::Error> {
        match state {
            StateDto::Open => Ok(Self::Open),
            StateDto::InProgress => Ok(Self::InProgress),
            StateDto::Blocked => Ok(Self::Blocked),
            StateDto::Done => Ok(Self::Done),
            StateDto::WontDo => Ok(Self::WontDo),
            StateDto::Became => Ok(Self::Became),
            StateDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::State }),
        }
    }
}

impl StateDto {
    /// The value as people read it: the domain's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Open => StateKind::Open.label(),
            Self::InProgress => StateKind::InProgress.label(),
            Self::Blocked => StateKind::Blocked.label(),
            Self::Done => StateKind::Done.label(),
            Self::WontDo => StateKind::WontDo.label(),
            Self::Became => StateKind::Became.label(),
            Self::Unknown => "Unknown",
        }
    }
}

/// Which part of the closed list a closed item belongs in, in the request's timezone: `today` for the same calendar
/// day, `this_week` for 1 to 6 days before, and `earlier` for anything older.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ClosedGroup)]
pub enum ClosedGroupDto {
    Today,
    ThisWeek,
    Earlier,
    /// A group this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<ClosedGroup> for ClosedGroupDto {
    fn from(group: ClosedGroup) -> Self {
        match group {
            ClosedGroup::Today => Self::Today,
            ClosedGroup::ThisWeek => Self::ThisWeek,
            ClosedGroup::Earlier => Self::Earlier,
        }
    }
}

/// An action the caller can take on an item. Clients show controls only for these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ItemAction)]
pub enum ItemActionDto {
    Edit,
    /// Move the item to another heap, of any team the caller may edit items in, on `POST …/move`. Offered for an open
    /// item the caller may edit.
    Move,
    ChangeState,
    Reopen,
    /// Close the note as became, on `POST …/became`. Offered for an open note the caller may edit; it is refused
    /// until something is made from the note.
    Became,
    /// Make a note or a reminder a task. Offered for an open note or reminder the caller may edit.
    MakeTask,
    /// Add a step to a task. Offered for an open task the caller may edit.
    AddStep,
    /// Ask a question or make a request on the item. Offered for an open item the caller may edit.
    AskQuestion,
    /// Add a comment to the item, on `POST …/comments`. Offered for an open or a closed item the caller may edit.
    Comment,
    /// Send the item to an agent, on `POST …/turn`. Offered for an open note or task the caller may edit that no
    /// agent has; a reminder must become a task first.
    SendToAgent,
    /// Take the item back from the agent, on `DELETE …/turn`. Offered for an open item the caller may edit that has
    /// an open turn.
    TakeBack,
    /// Let the agents try again, on `POST …/turn/retry`. Offered for an open item the caller may edit whose turn is
    /// stuck.
    Retry,
    /// Ask for changes, on `POST …/turn/redo`. Offered for an open item the caller may edit that has no open turn and
    /// whose latest turn reached a stable state short of done and was not redone yet. Only an item's own response
    /// carries it, not a list row.
    RedoTurn,
}

impl From<ItemAction> for ItemActionDto {
    fn from(action: ItemAction) -> Self {
        match action {
            ItemAction::Edit => Self::Edit,
            ItemAction::Move => Self::Move,
            ItemAction::ChangeState => Self::ChangeState,
            ItemAction::Reopen => Self::Reopen,
            ItemAction::Became => Self::Became,
            ItemAction::MakeTask => Self::MakeTask,
            ItemAction::AddStep => Self::AddStep,
            ItemAction::AskQuestion => Self::AskQuestion,
            ItemAction::Comment => Self::Comment,
            ItemAction::SendToAgent => Self::SendToAgent,
            ItemAction::TakeBack => Self::TakeBack,
            ItemAction::Retry => Self::Retry,
            ItemAction::RedoTurn => Self::RedoTurn,
        }
    }
}

/// Where a step stands. A step can move from any state to any other.
///
/// - `open`: still to do.
/// - `ticked`: done.
/// - `dropped`: no longer wanted. The step stays, shown as dropped, and doesn't count in the item's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = StepState)]
pub enum StepStateDto {
    Open,
    Ticked,
    Dropped,
    /// A state this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<StepState> for StepStateDto {
    fn from(state: StepState) -> Self {
        match state {
            StepState::Open => Self::Open,
            StepState::Ticked => Self::Ticked,
            StepState::Dropped => Self::Dropped,
        }
    }
}

impl TryFrom<StepStateDto> for StepState {
    type Error = ValidationError;

    /// Fails on a state this server doesn't know, which a request can carry.
    fn try_from(state: StepStateDto) -> Result<Self, Self::Error> {
        match state {
            StepStateDto::Open => Ok(Self::Open),
            StepStateDto::Ticked => Ok(Self::Ticked),
            StepStateDto::Dropped => Ok(Self::Dropped),
            StepStateDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::State }),
        }
    }
}

/// An action the caller can take on a step. Clients show controls only for these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = StepAction)]
pub enum StepActionDto {
    /// Change the step's title, context or state.
    Edit,
}

impl From<StepAction> for StepActionDto {
    fn from(action: StepAction) -> Self {
        match action {
            StepAction::Edit => Self::Edit,
        }
    }
}

/// One step of a task.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Step)]
pub struct StepDto {
    pub id: Uuid,
    /// The step's number within its item, given when it was added and never changed or reused. The step is named
    /// by its item's key and this number, as `k3x9a.3`, and its path is `…/items/{key}/steps/{number}`.
    pub number: u32,
    pub title: String,
    /// Markdown; `null` when there is none.
    pub context: Option<String>,
    pub state: StepStateDto,
    /// Send back in `If-Match` when editing the step. A step has its own version; writing it never changes the
    /// item's.
    pub version: u32,
    /// The note this step was made from (`POST …/to-step`), in the task's team. `null` for a step that wasn't made
    /// from a note.
    #[serde(default)]
    #[schema(required = true)]
    pub origin: Option<ItemOriginDto>,
    /// Who wrote it: who added it, or the note's author for a step made from a note. `null` when unknown, as for a
    /// step added before steps recorded it.
    #[serde(default)]
    #[schema(required = true)]
    pub created_by: Option<UserRefDto>,
    /// The run an agent wrote it in, as `created_by` says (for a step made from a note, the run that added the note,
    /// maybe on another item); `null` for a step a person wrote, or an unknown one.
    #[serde(default)]
    #[schema(required = true)]
    pub run_id: Option<Uuid>,
    /// Who last changed its title or context. `null` when nobody has since it was added (or since steps recorded
    /// it), or when unknown.
    #[serde(default)]
    #[schema(required = true)]
    pub edited_by: Option<UserRefDto>,
    /// The run an agent last changed its title or context in; `null` when a person did, or nobody has.
    #[serde(default)]
    #[schema(required = true)]
    pub edited_run_id: Option<Uuid>,
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<StepActionDto>,
}

impl StepDto {
    /// `step` with the `actions` the caller may take on it, the note it was made from when the caller may see it, and
    /// the users who wrote it and last changed its words, when known.
    pub fn new(
        step: &Step,
        actions: &[StepAction],
        origin: Option<ItemOriginDto>,
        created_by: Option<UserRefDto>,
        edited_by: Option<UserRefDto>,
    ) -> Self {
        Self {
            id: *step.id.as_uuid(),
            number: step.number.get(),
            title: step.title.as_str().to_owned(),
            context: step.context.as_ref().map(|context| context.as_str().to_owned()),
            state: step.state.into(),
            version: step.version.get(),
            origin,
            created_by,
            run_id: step.run_id.map(|run| *run.as_uuid()),
            edited_by,
            edited_run_id: step.edited_run_id.map(|run| *run.as_uuid()),
            allowed_actions: actions.iter().copied().map(Into::into).collect(),
        }
    }
}

/// What is being asked.
///
/// - `question`: free text, or a pick among `choices`.
/// - `request`: something to do, replied to with Done (pick 0) or Can't be done (pick 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = QuestionKind)]
pub enum QuestionKindDto {
    Question,
    Request,
    /// A link to work for the person to look at, replied to with `Approved` or `Changes asked`. Asked only by an agent
    /// doing a task.
    Review,
    /// One version of one of the item's documents, replied to with `Approve` or `Request changes`, on the document's
    /// page. Asked only by an agent doing a task.
    DocumentReview,
    /// The agent says nothing is left, replied to with `Close as done` or `Not yet`. Asked only by an agent doing a
    /// task. Agreeing closes the task.
    DoneProposal,
    /// A kind this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<QuestionKind> for QuestionKindDto {
    fn from(kind: QuestionKind) -> Self {
        match kind {
            QuestionKind::Question => Self::Question,
            QuestionKind::Request => Self::Request,
            QuestionKind::Review => Self::Review,
            QuestionKind::DocumentReview => Self::DocumentReview,
            QuestionKind::DoneProposal => Self::DoneProposal,
        }
    }
}

impl TryFrom<QuestionKindDto> for QuestionKind {
    type Error = ValidationError;

    /// Fails on a kind this server doesn't know, which a request can carry.
    fn try_from(kind: QuestionKindDto) -> Result<Self, Self::Error> {
        match kind {
            QuestionKindDto::Question => Ok(Self::Question),
            QuestionKindDto::Request => Ok(Self::Request),
            QuestionKindDto::Review => Ok(Self::Review),
            QuestionKindDto::DocumentReview => Ok(Self::DocumentReview),
            QuestionKindDto::DoneProposal => Ok(Self::DoneProposal),
            QuestionKindDto::Unknown => Err(ValidationError::ValueUnknown { field: Field::Kind }),
        }
    }
}

/// Whether a question still waits for a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = QuestionState)]
pub enum QuestionStateDto {
    Open,
    Answered,
    /// Closing the item took the question back, unanswered. Reopening the item doesn't bring it back, and it takes
    /// no reply.
    Withdrawn,
    /// A state this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<QuestionState> for QuestionStateDto {
    fn from(state: QuestionState) -> Self {
        match state {
            QuestionState::Open => Self::Open,
            QuestionState::Answered => Self::Answered,
            QuestionState::Withdrawn => Self::Withdrawn,
        }
    }
}

/// An action the caller can take on a question. Clients show controls only for these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = QuestionAction)]
pub enum QuestionActionDto {
    /// Reply to the question. Offered while it is open or answered, on an open item the caller may edit. On an answered
    /// question it changes the reply.
    Reply,
}

impl From<QuestionAction> for QuestionActionDto {
    fn from(action: QuestionAction) -> Self {
        match action {
            QuestionAction::Reply => Self::Reply,
        }
    }
}

/// The reply to a question.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = QuestionReply)]
pub struct QuestionReplyDto {
    /// Indices into the question's `choices`, ascending. Empty for a question without choices.
    pub picked: Vec<u32>,
    /// Markdown; `null` when there is none.
    pub comment: Option<String>,
    /// Who replied. `null` when it can't be traced.
    pub replied_by: Option<UserRefDto>,
    /// UTC milliseconds.
    pub replied_at: i64,
    /// When it was replied to, ready to show: "today", "2 days ago".
    pub replied_label: String,
}

/// What a review asks about.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Review)]
pub struct ReviewDto {
    /// The address of the work to look at: an absolute `http` or `https` link.
    pub link: String,
    /// The piece of work the review is about, which numbers its rounds. The link itself when the asker named none.
    pub piece: String,
    /// 1 plus the answered reviews of the same piece when this was asked; fixed then.
    pub round: u32,
}

/// The document a question points at.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = QuestionDocument)]
pub struct QuestionDocumentDto {
    /// The document's number on the item, as in `k3x9a.d1`.
    pub number: u32,
    /// The version a `document_review` asks about, fixed when it was asked; `null` for any other kind.
    pub version: Option<u32>,
}

/// One question, request, review or done proposal on an item.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Question)]
pub struct QuestionDto {
    /// The question's number within its item, given when it was asked and never changed or reused. The question is
    /// named by its item's key and this number, as `k3x9a.q2`, and its path is `…/items/{key}/questions/{number}`.
    pub number: u32,
    pub kind: QuestionKindDto,
    /// The short version: one line.
    pub text: String,
    /// The long version, Markdown; `null` when there is none.
    pub details: Option<String>,
    /// The labels to pick from, in order; empty when the reply is free text. A request always has `Done` and
    /// `Can't be done`, a review `Approved` and `Changes asked`, a document review `Approve` and `Request changes`,
    /// a done proposal `Close as done` and `Not yet`.
    pub choices: Vec<String>,
    /// Whether any number of choices may be picked, not just one.
    pub many: bool,
    /// The number of the item's step this is about, which may have been dropped since.
    pub step: Option<u32>,
    /// What a `review` or a `document_review` asks about, whose `piece` is then the document's name as `k3x9a.d1`;
    /// `null` for every other kind.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub review: Option<ReviewDto>,
    /// The document of the item this points at; `null` when it points at none. A `document_review` always has one,
    /// with the version asked about.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub document: Option<QuestionDocumentDto>,
    pub state: QuestionStateDto,
    /// Who asked. `null` when it can't be traced.
    pub asked_by: Option<UserRefDto>,
    /// UTC milliseconds.
    pub asked_at: i64,
    /// When it was asked, ready to show: "today", "2 days ago".
    pub asked_label: String,
    /// `null` unless the question is answered.
    pub reply: Option<QuestionReplyDto>,
    /// When closing the item withdrew the question, in UTC milliseconds; `null` unless the question is withdrawn.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub withdrawn_at: Option<i64>,
    /// Who closed the item and so withdrew the question. `null` unless the question is withdrawn, or when it can't be
    /// traced.
    #[serde(default)]
    #[schema(required = true)]
    pub withdrawn_by: Option<UserRefDto>,
    /// Send back in `If-Match` when replying. A question has its own version; writing it never changes the item's.
    pub version: u32,
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<QuestionActionDto>,
    /// Whether the person changed the reply after the start of the item's latest ended run, so an agent that read the
    /// old reply should act on the new one. `false` for a reply never changed, for an item with no ended run, for a
    /// question that isn't answered, and where the item's runs aren't read (Waiting for me).
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub changed_since_last_run: bool,
}

/// How far a task's steps have got.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = StepProgress)]
pub struct StepProgressDto {
    pub ticked: u32,
    /// Open and ticked steps. Dropped ones don't count.
    pub total: u32,
}

impl From<StepProgress> for StepProgressDto {
    fn from(progress: StepProgress) -> Self {
        Self {
            ticked: progress.ticked,
            total: progress.total,
        }
    }
}

/// A tag on an item: enough to show it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemTag)]
pub struct ItemTagDto {
    pub id: Uuid,
    pub name: String,
    // Defaults so this client reads a server older than tag colours, which leaves it out.
    #[serde(default)]
    #[schema(required = true)]
    pub color: TagColorDto,
}

impl From<&Tag> for ItemTagDto {
    fn from(tag: &Tag) -> Self {
        Self {
            id: *tag.id.as_uuid(),
            name: tag.name.as_str().to_owned(),
            color: tag.color.into(),
        }
    }
}

/// An item's value for one custom parameter.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemParameter)]
pub struct ItemParameterDto {
    pub parameter_id: Uuid,
    pub name: String,
    /// Only closed items, and items reopened since, list archived parameters, and only when they have a value.
    pub parameter_archived: bool,
    /// `null` when unset, which ranks as the parameter's lowest-priority option.
    pub option: Option<ItemOptionDto>,
}

/// The option an item has for a parameter.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemOption)]
pub struct ItemOptionDto {
    pub id: Uuid,
    pub label: String,
    /// Closed items keep archived options; open items switch to the replacement.
    pub archived: bool,
}

/// Another item, named where this one refers to it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemRef)]
pub struct ItemRefDto {
    pub id: Uuid,
    /// Unique within the heap; the item's path is `…/items/{key}`.
    pub key: String,
    pub title: String,
    /// Decoding tolerates an older server that doesn't send it, reading `Unknown`; this server always does.
    #[serde(default = "unknown_kind")]
    #[schema(required = true)]
    pub kind: KindDto,
    pub state: StateDto,
}

const fn unknown_kind() -> KindDto {
    KindDto::Unknown
}

/// How a blocker stopped holding the item it blocks. More ways can join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = BlockerGoneHow)]
pub enum BlockerGoneHowDto {
    /// Closed as done. Closing a blocker as done frees what it blocks in its heap, so this is an item blocked before
    /// that rule, or one left in another heap when the blocker moved.
    Done,
    /// Closed as won't do.
    WontDo,
    /// Closed as became: other items carry on its work.
    Became,
    /// Moved to another heap, and still open there; or to another team, whatever its state is there.
    Moved,
    /// A way this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<BlockerGone> for BlockerGoneHowDto {
    fn from(how: BlockerGone) -> Self {
        match how {
            BlockerGone::Done => Self::Done,
            BlockerGone::WontDo => Self::WontDo,
            BlockerGone::Became => Self::Became,
            BlockerGone::Moved => Self::Moved,
        }
    }
}

/// A blocker that stopped holding the item it blocks.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = BlockerGone)]
pub struct BlockerGoneDto {
    pub how: BlockerGoneHowDto,
    /// The heap of the item's team the blocker is in now, when it was moved away from the item's heap. `null` when it
    /// was moved to another team: it is never named then.
    pub moved_to: Option<HeapSummaryDto>,
}

impl From<ItemSummary> for ItemRefDto {
    fn from(item: ItemSummary) -> Self {
        Self {
            id: *item.id.as_uuid(),
            key: item.key.to_string(),
            title: item.title.as_str().to_owned(),
            kind: item.kind.into(),
            state: item.state.kind().into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Role)]
pub enum RoleDto {
    Admin,
    Member,
}

impl From<RoleDto> for Role {
    fn from(role: RoleDto) -> Self {
        match role {
            RoleDto::Admin => Self::Admin,
            RoleDto::Member => Self::Member,
        }
    }
}

impl From<Role> for RoleDto {
    fn from(role: Role) -> Self {
        match role {
            Role::Admin => Self::Admin,
            Role::Member => Self::Member,
        }
    }
}

/// A user, named where something refers to them: who made an audit entry, who added an item.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = UserRef)]
pub struct UserRefDto {
    pub id: Uuid,
    /// Their display name now.
    pub display_name: String,
}

impl From<&User> for UserRefDto {
    fn from(user: &User) -> Self {
        Self {
            id: *user.id.as_uuid(),
            display_name: user.display_name.as_str().to_owned(),
        }
    }
}

/// A due time, ready to show.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Due)]
pub struct DueDto {
    /// UTC milliseconds.
    pub at: i64,
    /// The calendar date in the request's timezone, `YYYY-MM-DD`, for date inputs.
    pub date: String,
    /// Exact deadline (`true`) or loose due time (`false`).
    pub firm: bool,
    /// "in a few weeks" for loose due times; "tomorrow" or "12 Mar" for deadlines, in the request's timezone.
    pub label: String,
    /// Only deadlines become overdue.
    pub overdue: bool,
}

/// A due time as entered: a calendar date, stored as the end of that day in the request's timezone.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = DueInput)]
pub struct DueInputDto {
    /// `YYYY-MM-DD`.
    #[schema(example = "2027-03-12")]
    pub date: String,
    pub firm: bool,
}

impl DueInputDto {
    /// The due time this input stands for in `tz`. Fails with `DueDateInvalid` for a date that isn't `YYYY-MM-DD`
    /// or is out of range.
    pub fn to_due(&self, tz: &TimeZone) -> Result<Due, ValidationError> {
        let at = Timestamp::at_end_of_day(self.parse_date()?, tz).ok_or(ValidationError::DueDateInvalid)?;
        Ok(Due { at, firm: self.firm })
    }

    /// The first millisecond of the date in `tz`, which is when a reminder for that date joins the list. Fails as
    /// [`Self::to_due`] does.
    pub fn to_start_of_day(&self, tz: &TimeZone) -> Result<Timestamp, ValidationError> {
        Timestamp::at_start_of_day(self.parse_date()?, tz).ok_or(ValidationError::DueDateInvalid)
    }

    fn parse_date(&self) -> Result<jiff::civil::Date, ValidationError> {
        self.date.parse().map_err(|_| ValidationError::DueDateInvalid)
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Item)]
pub struct ItemDto {
    pub id: Uuid,
    /// Five characters, unique within the heap and never changed; the item's path is `…/items/{key}`.
    #[schema(example = "k3x9a")]
    pub key: String,
    pub heap_id: Uuid,
    pub title: String,
    /// `null` when unset, and in the ranked list, the closed list and every other list: only one item carries its
    /// description.
    pub description: Option<String>,
    pub kind: KindDto,
    /// How far the item has been prepared. `null` when the item is closed.
    pub stage: Option<StageDto>,
    /// The stages the caller may set now, in table order: all three on an open task, the first two on an open note.
    /// Empty when the item is closed, and when the caller can't edit it.
    #[serde(deserialize_with = "crate::common::known_values")]
    pub stage_choices: Vec<StageDto>,
    pub state: StateDto,
    /// The item this one waits for. Set only on blocked items, and only when a blocker was picked. It can be closed
    /// as won't do, or done before closing a blocker as done freed what it blocks, or in another heap after a move:
    /// then `blocker_gone` says so. `null` when the blocker moved to another team, which is never named; then
    /// `blocker_gone` says it moved, with no heap.
    pub blocked_by: Option<ItemRefDto>,
    /// Why the item is blocked, in words, as set when it was blocked. Set only on blocked items, and only when
    /// given; cleared when the item leaves blocked.
    pub blocked_reason: Option<String>,
    /// How the blocker stopped holding the item, when it did: closed, or moved to another heap. The item stays blocked
    /// and waits for the caller (`waits_for_you`), who unblocks it, closes it or picks another blocker. `null`
    /// otherwise.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub blocker_gone: Option<BlockerGoneDto>,
    /// The items made from this one, oldest first, in any state and heap. `null` in the ranked list and other lists;
    /// on one item and in the closed list it is a list, empty when nothing was made from it.
    #[serde(default)]
    #[schema(required = true)]
    pub became: Option<Vec<MadeItemDto>>,
    /// The steps of other tasks made from this note, oldest first (`item to-step`), in any task state and heap. `null`
    /// in the ranked list and other lists; on one item and in the closed list it is a list, empty when no step was
    /// made from it.
    #[serde(default)]
    #[schema(required = true)]
    pub became_steps: Option<Vec<MadeStepDto>>,
    /// The heaps made from this note, oldest first (`heap add --from`). `null` in the ranked list and other lists; on
    /// one item and in the closed list it is a list, empty when no heap was made from it.
    #[serde(default)]
    #[schema(required = true)]
    pub became_heaps: Option<Vec<crate::waiting::ItemHeapDto>>,
    pub need: NeedDto,
    /// `null` when unset.
    pub effort: Option<SizeDto>,
    /// `null` when unset.
    pub impact: Option<SizeDto>,
    pub due: Option<DueDto>,
    /// When a reminder joins the list: the start of its date. Before that it's out of the list. UTC milliseconds.
    /// Set only when `kind` is `reminder`; `null` otherwise, a task that was a reminder included.
    pub arrives_at: Option<i64>,
    /// Which way a person placed the item against where its fields put it (`…/place`): `up` or `down`. `null` when it
    /// is not placed. The multiplier itself is never shown.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub placement: Option<PlacementDto>,
    /// By name.
    pub tags: Vec<ItemTagDto>,
    /// A value, or `null`, for every parameter of the heap in use, and the item's values of archived parameters,
    /// by parameter name.
    pub parameters: Vec<ItemParameterDto>,
    /// UTC milliseconds.
    pub created_at: i64,
    /// How long ago it was added, ready to show: "today", "yesterday", "4 days ago", "3 weeks ago", in the request's
    /// timezone.
    pub created_label: String,
    /// Who added it. `null` only for an item added before creators were recorded, whose creation couldn't be traced.
    pub created_by: Option<UserRefDto>,
    /// UTC milliseconds; set exactly when the item is closed.
    pub closed_at: Option<i64>,
    /// When it was closed, ready to show ("yesterday", "3 Nov").
    pub closed_label: Option<String>,
    /// Who closed it. `null` when the item is open, or was closed before who closed it was recorded.
    pub closed_by: Option<UserRefDto>,
    /// Which part of the closed list it belongs in. `null` when the item is open. Clients group consecutive items
    /// with the same group.
    pub closed_group: Option<ClosedGroupDto>,
    /// A task's steps in order, dropped ones included; empty for a note. `null` in the ranked list and the closed
    /// list, which carry only `step_progress`: read the item for its steps.
    pub steps: Option<Vec<StepDto>>,
    /// Ticked of open and ticked steps. `null` when the item has no open or ticked step. On every response,
    /// lists included.
    pub step_progress: Option<StepProgressDto>,
    /// The item's questions and requests in number order, answered ones included. `null` in the ranked list and the
    /// closed list: read the item for its questions.
    pub questions: Option<Vec<QuestionDto>>,
    /// The item's comments in number order, oldest first. `null` in the ranked list and the closed list: read the
    /// item for its comments.
    pub comments: Option<Vec<CommentDto>>,
    /// The item's documents in number order, each with a summary of every version. `null` in the ranked list and the
    /// closed list: read the item for its documents.
    pub documents: Option<Vec<DocumentDto>>,
    /// The item's runs, newest first by when they started; `[]` when it has none. `null` in the ranked list and the
    /// closed list: read the item for its runs.
    #[serde(default)]
    #[schema(required = true)]
    pub runs: Option<Vec<ItemRunDto>>,
    /// What the runs and their reviews cost in US dollars: the sum of those that reported a cost. `null` in the
    /// ranked list and the closed list, and when no run or review has a cost.
    #[serde(default)]
    #[schema(required = true)]
    pub runs_cost_usd: Option<f64>,
    /// The item's turns, newest first by when they opened, open and ended, each with who held it and who ended it; `[]`
    /// when it has none. `null` in the ranked list and the closed list: read the item for its turns.
    #[serde(default)]
    #[schema(required = true)]
    pub turns: Option<Vec<ItemTurnDto>>,
    /// Whether the item is open, in an active heap, and has an open question, a stuck agent turn or a gone blocker,
    /// and its open turn, if any, is not held by someone else: it waits for the caller, and `GET /me/waiting` lists
    /// it. On every response, lists included; always `false` on a closed item and in an archived heap.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub waits_for_you: bool,
    /// The open turn: the item was sent to an agent and not taken back. `null` when there is none, and on a closed
    /// item. Taking the item back, starting it, closing it and archiving its heap end the turn.
    #[serde(default)]
    #[schema(required = true)]
    pub turn: Option<TurnDto>,
    /// The goal a turn of reach `one` opened now would have (`GoalDto` says what each is), so a client can show it
    /// before the item is sent. A note as written sent `all_the_way` opens at `defined` instead. `null` on a closed
    /// item and on a reminder (no turn opens on one).
    #[serde(default)]
    #[schema(required = true)]
    pub next_goal: Option<GoalDto>,
    /// The goals a turn of reach `one` opened now may go to, `next_goal` first: also `defined` on a note as written
    /// (which `all_the_way` opens at, whichever is asked). Empty when `next_goal` is null. Whether the item may be
    /// sent at all is `allowed_actions` (`send_to_agent`).
    #[serde(default)]
    #[schema(required = true)]
    pub goal_choices: Vec<GoalDto>,
    /// Whether an agent has the item: it is open, its heap is active, it has an open turn, and it doesn't wait for
    /// the caller. Who has an item never changes its place in the list. On every response, lists included; always
    /// `false` on a closed item and in an archived heap.
    #[serde(default)]
    #[schema(required = true)]
    pub with_agent: bool,
    /// Where the item stands with the agents: `running`, `queued`, `waits` (an open turn that waits for the person),
    /// `stuck` or `none` (no open turn). On every response, lists included.
    #[serde(default)]
    #[schema(required = true)]
    pub agent_state: AgentStateDto,
    /// The user who holds the item's open turn, the person whose agent has it: the same person as `turn.opened_by`,
    /// given beside `agent_state` so clients needn't read the turn. `null` when there is no open turn
    /// (`agent_state` `none`) or the holder can't be traced. On every response, lists included.
    #[serde(default)]
    #[schema(required = true)]
    pub holder: Option<UserRefDto>,
    /// The item this one was made from: the note it was split from, or the item of the run that added it. `null` when
    /// it has no origin, when the
    /// caller can't view the origin's heap, and in the ranked list and the closed list, which don't look it up.
    #[serde(default)]
    #[schema(required = true)]
    pub origin: Option<ItemOriginDto>,
    /// Whether an agent run added the item. Unlike `origin`, it is set for a caller who can't see the origin.
    #[serde(default)]
    #[schema(required = true)]
    pub added_in_run: bool,
    /// The note this item was split from holds it for the caller: its open turn is someone else's and the item has
    /// none of its own, so only that person may change it, and taking it back is done on the note (`origin`). `null`
    /// otherwise, and for the holder. `allowed_actions` already say what the caller may do.
    #[serde(default)]
    #[schema(required = true)]
    pub held_with_note: Option<HeldWithNoteDto>,
    /// Only in the answer to adding an item: why the heap's agents didn't prepare it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_sent: Option<NotSentDto>,
    /// The time of the newest entry of the item's history, its steps, comments, questions and documents included.
    /// UTC milliseconds. Send it back as `changed_at` when sending the item to an agent or asking for
    /// changes, so the server refuses if someone else changed it since. `null` in the ranked list and other lists, and
    /// on an item with no history.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub changed_at: Option<i64>,
    /// Send back in `If-Match` when editing.
    pub version: u32,
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<ItemActionDto>,
}

/// The open turn of the note an item was split from, which holds the item for the caller.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = HeldWithNote)]
pub struct HeldWithNoteDto {
    /// The person whose agent has the note.
    pub holder: UserRefDto,
    /// How long ago the turn opened, as `turn.opened_label` says it.
    pub opened_label: String,
}

/// Which way a placed item sits against where its fields would put it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Placement)]
pub enum PlacementDto {
    Up,
    Down,
    /// A direction this client doesn't know: one the server added later. Only read, never sent, so it isn't in the
    /// API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<PlacementDirection> for PlacementDto {
    fn from(direction: PlacementDirection) -> Self {
        match direction {
            PlacementDirection::Up => Self::Up,
            PlacementDirection::Down => Self::Down,
        }
    }
}

/// An item a note was split into, as the note's `became` lists it, with the heap it is in now.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = MadeItem)]
pub struct MadeItemDto {
    pub id: Uuid,
    /// Unique within the heap; the item's path is `…/items/{key}`.
    pub key: String,
    pub title: String,
    pub kind: KindDto,
    pub state: StateDto,
    /// The heap it is in now, and its team.
    pub heap: crate::waiting::ItemHeapDto,
}

/// A step a note became, as the note's `became_steps` lists it, with the task it is a step of.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = MadeStep)]
pub struct MadeStepDto {
    /// The step's number within its task.
    pub number: u32,
    pub title: String,
    pub state: StepStateDto,
    /// The task the step belongs to.
    pub task: MadeStepTaskDto,
}

/// The task a step a note became belongs to.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = MadeStepTask)]
pub struct MadeStepTaskDto {
    pub id: Uuid,
    /// Unique within the heap; the task's path is `…/items/{key}`.
    pub key: String,
    pub title: String,
    /// The heap it is in now, and its team.
    pub heap: crate::waiting::ItemHeapDto,
}

/// The item another item was made from, named where the second refers to it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemOrigin)]
pub struct ItemOriginDto {
    pub id: Uuid,
    /// Unique within the heap; the item's path is `…/items/{key}`.
    pub key: String,
    pub title: String,
    pub kind: KindDto,
    /// The heap it is in now, and its team.
    pub heap: crate::waiting::ItemHeapDto,
}

/// One labelled reason for an item's position.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Contributor)]
pub struct ContributorDto {
    pub factor: FactorDto,
    pub label: String,
    /// Share of the item's priority, 1 to 100.
    pub share_percent: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = Factor)]
pub enum FactorDto {
    /// How much the item is needed.
    Need,
    Age,
    Deadline,
    Value,
    /// A custom parameter.
    Parameter,
    /// The item's highest-ranked tag in the heap's tag order.
    Tags,
    /// Priority taken on from an item this one blocks.
    Blocks,
    /// The item was placed by hand: "Moved up" or "Moved down".
    Placement,
    /// A factor this client doesn't know: one the server added later. Clients show the contributor's `label`, which
    /// the server writes, so they needn't know every factor. Only read, never sent, so it isn't in the API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<Contributor> for ContributorDto {
    fn from(contributor: Contributor) -> Self {
        let factor = match contributor.factor {
            Factor::Need => FactorDto::Need,
            Factor::Age => FactorDto::Age,
            Factor::Deadline => FactorDto::Deadline,
            Factor::Value => FactorDto::Value,
            Factor::Parameter => FactorDto::Parameter,
            Factor::Tags => FactorDto::Tags,
            Factor::Blocks => FactorDto::Blocks,
            Factor::Placement => FactorDto::Placement,
        };
        Self {
            factor,
            label: contributor.label,
            share_percent: contributor.share_percent,
        }
    }
}

/// One thing keeping an item from ranking higher, which the person could change.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = HeldBack)]
pub struct HeldBackDto {
    pub gap: HeldBackGapDto,
    /// Ready to show, for example "No due date".
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = HeldBackGap)]
pub enum HeldBackGapDto {
    /// The need is an idea or nice to have.
    Need,
    /// There is no due date.
    Due,
    /// Effort or impact is unset.
    Size,
    /// The item's best ranked tag is low in the heap's tag order.
    Tags,
    /// A gap this client doesn't know: one the server added later. Clients show the entry's `label`, which the
    /// server writes. Only read, never sent, so it isn't in the API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<HeldBack> for HeldBackDto {
    fn from(held_back: HeldBack) -> Self {
        let gap = match held_back.gap {
            Gap::Need => HeldBackGapDto::Need,
            Gap::Due => HeldBackGapDto::Due,
            Gap::Size => HeldBackGapDto::Size,
            Gap::Tags => HeldBackGapDto::Tags,
        };
        Self {
            gap,
            label: held_back.label,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = RankedItem)]
pub struct RankedItemDto {
    /// 1-based position within its group.
    pub position: u32,
    /// The biggest reasons for the position, largest first.
    pub contributors: Vec<ContributorDto>,
    /// What keeps the item from ranking higher, in a fixed order: need, due date, sizes. Empty for the top item.
    /// Only things a person could change, and only while the heap's weight for them is above 0.
    pub held_back_by: Vec<HeldBackDto>,
    pub item: ItemDto,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = HeapSummary)]
pub struct HeapSummaryDto {
    pub id: Uuid,
    pub team_id: Uuid,
    /// Unique within the team; the heap's path is `/teams/{team}/heaps/{slug}`.
    pub slug: String,
    pub name: String,
    pub archived: bool,
}

impl From<&Heap> for HeapSummaryDto {
    fn from(heap: &Heap) -> Self {
        Self {
            id: *heap.id.as_uuid(),
            team_id: *heap.team_id.as_uuid(),
            slug: heap.slug.to_string(),
            name: heap.name.as_str().to_owned(),
            archived: heap.is_archived(),
        }
    }
}

/// Deserializes a list of a closed set, such as `allowed_actions`, leaving out the values this client doesn't know.
///
/// Adding an action is an additive change (engineering-principles.md, API, The contract §4), so a client
/// built before the action existed reads the list without it, and offers only what it knows.
/// Responses only: the server never reads these lists, so what it accepts doesn't change.
pub(crate) fn known_values<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value<T> {
        Known(T),
        Unknown(serde::de::IgnoredAny),
    }
    let values = Vec::<Value<T>>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| match value {
            Value::Known(known) => Some(known),
            Value::Unknown(_) => None,
        })
        .collect())
}

/// Deserializes a field that can be absent (leave unchanged) or a value, and refuses `null`, for fields where
/// "clear" is spelled differently (an empty list). Without this, `null` would silently mean "unchanged".
pub(crate) fn non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    refuse_null(deserializer, "must not be null; send [] to clear")
}

/// As [`non_null`], for a field that can't be cleared at all, such as need.
pub(crate) fn never_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    refuse_null(
        deserializer,
        "must not be null; it can't be cleared, so leave it out to keep it",
    )
}

fn refuse_null<'de, D, T>(deserializer: D, message: &'static str) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)?
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom(message))
}

/// Deserializes a field that can be absent (leave unchanged), `null` (clear) or a value (set).
pub(crate) fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;
    use serde_json::json;

    use super::*;
    use crate::audit::{AuditActionDto, AuditLogDto};
    use crate::me::{MeActionDto, MeDto};
    use crate::turns::{GoalDto, ReachDto, TurnSourceDto};

    #[gtest]
    fn a_value_reads_as_the_domains_label() {
        expect_that!(NeedDto::NiceToHave.label(), eq("Nice to have"));
        expect_that!(SizeDto::Xl.label(), eq("XL"));
        expect_that!(StateDto::Unknown.label(), eq("Unknown"));
    }

    /// A ranked item as a later server might send it: an action and a factor this client has never heard of.
    fn question_from_a_later_server() -> serde_json::Value {
        json!([{
            "number": 1, "kind": "poll", "text": "Look", "details": null, "choices": [], "many": false,
            "step": null, "state": "parked", "asked_by": null, "asked_at": 0, "asked_label": "today",
            "reply": null, "version": 1, "allowed_actions": ["reply", "withdraw"],
        }])
    }

    fn ranked_item_from_a_later_server() -> serde_json::Value {
        json!({
            "position": 1,
            "contributors": [
                { "factor": "momentum", "label": "Picked up again", "share_percent": 60 },
                { "factor": "need", "label": "Critical", "share_percent": 40 },
            ],
            "held_back_by": [
                { "gap": "momentum", "label": "Too calm" },
                { "gap": "due", "label": "No due date" },
            ],
            "item": {
                "id": Uuid::nil(), "key": "k3x9a", "heap_id": Uuid::nil(), "title": "Rotate the certs",
                "description": null, "kind": "habit", "stage": "reviewed", "stage_choices": [], "state": "done", "blocked_by": null, "blocked_reason": null, "need": "critical", "effort": null,
                "impact": null, "due": null, "tags": [], "parameters": [], "created_at": 0, "created_label": "today",
                "created_by": null, "closed_at": 0, "closed_label": "today", "closed_by": null,
                "closed_group": "last_month",
                "turn": { "reach": "until_done", "goal": "reviewed", "going_to": "reviewed", "line": null, "source": "schedule", "opened_at": 0, "opened_by": null },
                "version": 1, "allowed_actions": ["edit", "archive", "reopen"],
                "steps": [{
                    "id": Uuid::nil(), "number": 1, "title": "Run in staging", "context": null, "state": "parked",
                    "version": 1, "allowed_actions": ["edit", "reorder"],
                }],
                "step_progress": null,
                "questions": question_from_a_later_server(),
            },
        })
    }

    #[gtest]
    fn values_a_later_server_added_dont_stop_a_client_reading_the_list() -> googletest::Result<()> {
        let ranked: RankedItemDto = serde_json::from_value(ranked_item_from_a_later_server())?;

        expect_that!(
            ranked.item.allowed_actions,
            elements_are![eq(&ItemActionDto::Edit), eq(&ItemActionDto::Reopen)]
        );
        expect_that!(ranked.contributors[0].factor, eq(FactorDto::Unknown));
        expect_that!(ranked.contributors[0].label, eq("Picked up again"));
        expect_that!(ranked.contributors[1].factor, eq(FactorDto::Need));
        expect_that!(ranked.held_back_by[0].gap, eq(HeldBackGapDto::Unknown));
        expect_that!(ranked.held_back_by[1].gap, eq(HeldBackGapDto::Due));
        expect_that!(ranked.item.closed_group, some(eq(ClosedGroupDto::Unknown)));
        expect_that!(ranked.item.kind, eq(KindDto::Unknown));
        expect_that!(ranked.item.stage, some(eq(StageDto::Unknown)));
        let turn = ranked.item.turn.or_fail()?;
        expect_that!(turn.reach, eq(ReachDto::Unknown));
        expect_that!(turn.goal, eq(GoalDto::Unknown));
        expect_that!(turn.going_to, eq(GoalDto::Unknown));
        expect_that!(turn.source, eq(TurnSourceDto::Unknown));
        let steps = ranked.item.steps.or_fail()?;
        expect_that!(steps[0].state, eq(StepStateDto::Unknown));
        expect_that!(steps[0].allowed_actions, elements_are![eq(&StepActionDto::Edit)]);
        let questions = ranked.item.questions.or_fail()?;
        expect_that!(questions[0].kind, eq(QuestionKindDto::Unknown));
        expect_that!(questions[0].state, eq(QuestionStateDto::Unknown));
        expect_that!(
            questions[0].allowed_actions,
            elements_are![eq(&QuestionActionDto::Reply)]
        );
        Ok(())
    }

    #[gtest]
    fn an_audit_action_a_later_server_added_doesnt_stop_a_client_reading_the_history() -> googletest::Result<()> {
        let entry = |action: &str| {
            json!({
                "id": Uuid::nil(), "created_at": 0, "created_label": "today",
                "actor": { "id": Uuid::nil(), "display_name": "Ada" },
                "action": action, "phrase": "did something", "names_entity": true,
                "entity": { "type": "item", "id": Uuid::nil(), "label": "Rotate the certs" },
                "changes": [], "diff": {},
            })
        };
        let log: AuditLogDto = serde_json::from_value(json!({
            "entries": [entry("question_asked"), entry("item_pinned")],
            "next_cursor": null,
        }))?;

        expect_that!(log.entries[0].action, eq(AuditActionDto::QuestionAsked));
        expect_that!(log.entries[1].action, eq(AuditActionDto::Unknown));
        expect_that!(log.entries[1].phrase, eq("did something"));
        Ok(())
    }

    #[gtest]
    fn an_account_action_a_later_server_added_is_left_out() -> googletest::Result<()> {
        let me: MeDto = serde_json::from_value(json!({
            "user": { "id": Uuid::nil(), "username": "ada", "email": "ada@example.test", "display_name": "Ada", "version": 1 },
            "teams": [],
            "allowed_actions": ["sign_out", "export_data", "create_team"],
        }))?;

        expect_that!(
            me.allowed_actions,
            elements_are![eq(&MeActionDto::SignOut), eq(&MeActionDto::CreateTeam)]
        );
        Ok(())
    }

    #[gtest]
    fn an_item_state_a_later_server_added_reads_as_unknown_and_is_refused_in_a_request() -> googletest::Result<()> {
        let item: ItemRefDto = serde_json::from_value(json!({
            "id": Uuid::nil(), "key": "k3x9a", "title": "Rotate the certs", "state": "merged",
        }))?;

        expect_that!(item.state, eq(StateDto::Unknown));
        // An older server sends no kind on a referenced item.
        expect_that!(item.kind, eq(KindDto::Unknown));
        expect_that!(StateKind::try_from(StateDto::Unknown), err(anything()));
        Ok(())
    }

    #[gtest]
    fn values_a_client_doesnt_know_are_never_sent() {
        // The server never makes one, and a client that read one can't send it back as if it were a real value.
        expect_that!(serde_json::to_value(FactorDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(ClosedGroupDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(KindDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(StageDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(StepStateDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(StateDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(QuestionKindDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(QuestionStateDto::Unknown), err(anything()));
        expect_that!(serde_json::to_value(AuditActionDto::Unknown), err(anything()));
    }

    #[gtest]
    fn a_request_still_refuses_a_value_it_doesnt_know() {
        // Leniency is for reading responses: the enums the server reads from requests stay strict.
        expect_that!(serde_json::from_value::<NeedDto>(json!("urgent")), err(anything()));
        expect_that!(serde_json::from_value::<SizeDto>(json!("xxl")), err(anything()));
        expect_that!(serde_json::from_value::<RoleDto>(json!("owner")), err(anything()));
    }
}
