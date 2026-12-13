//! Reading the audit log: a heap's history and a team's history, or one entity's within them.

use domain::audit::{AuditAction, AuditSource, EntityType};
use domain::text_diff::{DiffPiece, DiffPieceKind, WordDiff};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::common::UserRefDto;
use crate::waiting::ItemHeapDto;

#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditQueryDto {
    /// Only the history of this entity: an item, tag, saved view or parameter of the heap, or the heap itself; for
    /// a team, the team, one of its heaps, or a member.
    pub entity_id: Option<Uuid>,
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
    /// Page size, 1 to 200. Defaults to 50.
    pub limit: Option<u64>,
}

/// What was done. Each action is shown to those who may take it: members see item, tag and saved view changes,
/// admins see everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = AuditAction)]
pub enum AuditActionDto {
    UserRegistered,
    UserUpdated,
    TeamCreated,
    TeamUpdated,
    MemberAdded,
    MemberRoleChanged,
    MemberRemoved,
    MemberLeft,
    TeamAddBlockLifted,
    MemberJoined,
    GroupMemberAdded,
    GroupMemberRemoved,
    HeapCreated,
    HeapUpdated,
    HeapContextUpdated,
    HeapArchived,
    HeapUnarchived,
    HeapParentChanged,
    HeapPriorityChanged,
    DefaultHeapChanged,
    ItemOpeningChanged,
    AgentHeapAdded,
    AgentHeapRemoved,
    AgentRemoved,
    ItemCreated,
    ItemUpdated,
    ItemMoved,
    ItemPlaced,
    StepAdded,
    StepUpdated,
    QuestionAsked,
    QuestionAnswered,
    ReplyChanged,
    QuestionWithdrawn,
    CommentAdded,
    DocumentPublished,
    DocumentCommentAdded,
    TurnOpened,
    TurnTakenBack,
    TurnReached,
    TurnHandedBack,
    TurnWatching,
    TurnRetried,
    TurnRedone,
    TagCreated,
    TagUpdated,
    TagMerged,
    SavedViewCreated,
    SavedViewUpdated,
    SavedViewArchived,
    SavedViewUnarchived,
    ParameterCreated,
    ParameterUpdated,
    ParameterArchived,
    ParameterMerged,
    OptionArchived,
    InviteLinkCreated,
    InviteLinkRevoked,
    PasswordChanged,
    PasswordResetLinkMade,
    PasswordReset,
    AccountDeactivated,
    AccountReactivated,
    AccountSignInsEnded,
    EmailChangeAsked,
    EmailChanged,
    EmailConfirmed,
    OperatorGranted,
    OperatorRemoved,
    JiraLinked,
    JiraUnlinked,
    /// An action this client doesn't know: one the server added later. Only read, never sent, so it isn't in the
    /// API's schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<AuditAction> for AuditActionDto {
    fn from(action: AuditAction) -> Self {
        match action {
            AuditAction::UserRegistered => Self::UserRegistered,
            AuditAction::UserUpdated => Self::UserUpdated,
            AuditAction::TeamCreated => Self::TeamCreated,
            AuditAction::TeamUpdated => Self::TeamUpdated,
            AuditAction::MemberAdded => Self::MemberAdded,
            AuditAction::MemberRoleChanged => Self::MemberRoleChanged,
            AuditAction::MemberRemoved => Self::MemberRemoved,
            AuditAction::MemberLeft => Self::MemberLeft,
            AuditAction::TeamAddBlockLifted => Self::TeamAddBlockLifted,
            AuditAction::MemberJoined => Self::MemberJoined,
            AuditAction::GroupMemberAdded => Self::GroupMemberAdded,
            AuditAction::GroupMemberRemoved => Self::GroupMemberRemoved,
            AuditAction::HeapCreated => Self::HeapCreated,
            AuditAction::HeapUpdated => Self::HeapUpdated,
            AuditAction::HeapContextUpdated => Self::HeapContextUpdated,
            AuditAction::HeapArchived => Self::HeapArchived,
            AuditAction::HeapUnarchived => Self::HeapUnarchived,
            AuditAction::HeapParentChanged => Self::HeapParentChanged,
            AuditAction::HeapPriorityChanged => Self::HeapPriorityChanged,
            AuditAction::DefaultHeapChanged => Self::DefaultHeapChanged,
            AuditAction::ItemOpeningChanged => Self::ItemOpeningChanged,
            AuditAction::AgentHeapAdded => Self::AgentHeapAdded,
            AuditAction::AgentHeapRemoved => Self::AgentHeapRemoved,
            AuditAction::AgentRemoved => Self::AgentRemoved,
            AuditAction::ItemCreated => Self::ItemCreated,
            AuditAction::ItemUpdated => Self::ItemUpdated,
            AuditAction::ItemMoved => Self::ItemMoved,
            AuditAction::ItemPlaced => Self::ItemPlaced,
            AuditAction::StepAdded => Self::StepAdded,
            AuditAction::StepUpdated => Self::StepUpdated,
            AuditAction::QuestionAsked => Self::QuestionAsked,
            AuditAction::QuestionAnswered => Self::QuestionAnswered,
            AuditAction::ReplyChanged => Self::ReplyChanged,
            AuditAction::QuestionWithdrawn => Self::QuestionWithdrawn,
            AuditAction::CommentAdded => Self::CommentAdded,
            AuditAction::DocumentPublished => Self::DocumentPublished,
            AuditAction::DocumentCommentAdded => Self::DocumentCommentAdded,
            AuditAction::TurnOpened => Self::TurnOpened,
            AuditAction::TurnTakenBack => Self::TurnTakenBack,
            AuditAction::TurnReached => Self::TurnReached,
            AuditAction::TurnHandedBack => Self::TurnHandedBack,
            AuditAction::TurnWatching => Self::TurnWatching,
            AuditAction::TurnRetried => Self::TurnRetried,
            AuditAction::TurnRedone => Self::TurnRedone,
            AuditAction::TagCreated => Self::TagCreated,
            AuditAction::TagUpdated => Self::TagUpdated,
            AuditAction::TagMerged => Self::TagMerged,
            AuditAction::SavedViewCreated => Self::SavedViewCreated,
            AuditAction::SavedViewUpdated => Self::SavedViewUpdated,
            AuditAction::SavedViewArchived => Self::SavedViewArchived,
            AuditAction::SavedViewUnarchived => Self::SavedViewUnarchived,
            AuditAction::ParameterCreated => Self::ParameterCreated,
            AuditAction::ParameterUpdated => Self::ParameterUpdated,
            AuditAction::ParameterArchived => Self::ParameterArchived,
            AuditAction::ParameterMerged => Self::ParameterMerged,
            AuditAction::OptionArchived => Self::OptionArchived,
            AuditAction::InviteLinkCreated => Self::InviteLinkCreated,
            AuditAction::InviteLinkRevoked => Self::InviteLinkRevoked,
            AuditAction::PasswordChanged => Self::PasswordChanged,
            AuditAction::PasswordResetLinkMade => Self::PasswordResetLinkMade,
            AuditAction::PasswordReset => Self::PasswordReset,
            AuditAction::AccountDeactivated => Self::AccountDeactivated,
            AuditAction::AccountReactivated => Self::AccountReactivated,
            AuditAction::AccountSignInsEnded => Self::AccountSignInsEnded,
            AuditAction::EmailChangeAsked => Self::EmailChangeAsked,
            AuditAction::EmailChanged => Self::EmailChanged,
            AuditAction::EmailConfirmed => Self::EmailConfirmed,
            AuditAction::OperatorGranted => Self::OperatorGranted,
            AuditAction::OperatorRemoved => Self::OperatorRemoved,
            AuditAction::JiraLinked => Self::JiraLinked,
            AuditAction::JiraUnlinked => Self::JiraUnlinked,
        }
    }
}

/// The kind of thing an entry is about. Members are `user`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = AuditEntityType)]
pub enum EntityTypeDto {
    User,
    Team,
    Heap,
    Item,
    Tag,
    SavedView,
    Parameter,
    InviteLink,
}

impl From<EntityType> for EntityTypeDto {
    fn from(entity: EntityType) -> Self {
        match entity {
            EntityType::User => Self::User,
            EntityType::Team => Self::Team,
            EntityType::Heap => Self::Heap,
            EntityType::Item => Self::Item,
            EntityType::Tag => Self::Tag,
            EntityType::SavedView => Self::SavedView,
            EntityType::Parameter => Self::Parameter,
            EntityType::InviteLink => Self::InviteLink,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditEntity)]
pub struct AuditEntityDto {
    #[serde(rename = "type")]
    pub entity_type: EntityTypeDto,
    pub id: Uuid,
    /// What it is called now: an item's title, a tag's name, a member's display name.
    pub label: String,
}

/// One changed field, ready to show.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditChange)]
pub struct AuditChangeDto {
    /// The field as the diff names it: `title`, `tags`, or `parameters.<id>` for one parameter's value.
    pub field: String,
    /// The field in words.
    pub label: String,
    /// `null` when it had no value, and for values with no short form, such as what a saved view shows.
    pub before: Option<String>,
    pub after: Option<String>,
    /// The edit as a word diff. Only for an edited item title or context, step title or context, or heap context
    /// with a value before and after; `null` otherwise, and when too little stayed the same, so both are shown in
    /// full.
    #[serde(default)]
    #[schema(required = true)]
    pub text_diff: Option<AuditTextDiffDto>,
}

/// An edited text as a word diff, whitespace and line breaks kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditTextDiff)]
pub struct AuditTextDiffDto {
    /// In order: the same and removed pieces make `before`, the same and added pieces make `after`. Neighbours are
    /// never of the same kind.
    pub pieces: Vec<AuditDiffPieceDto>,
    /// Whether every word stayed and only the whitespace between them changed.
    pub spacing_only: bool,
}

impl From<WordDiff> for AuditTextDiffDto {
    fn from(diff: WordDiff) -> Self {
        Self {
            pieces: diff.pieces.into_iter().map(Into::into).collect(),
            spacing_only: diff.spacing_only,
        }
    }
}

/// Whether a piece of a text diff is in both versions, only the new one or only the old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = AuditDiffPieceKind)]
pub enum AuditDiffPieceKindDto {
    Same,
    Added,
    Removed,
}

/// A stretch of text that is the same, added or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditDiffPiece)]
pub struct AuditDiffPieceDto {
    pub kind: AuditDiffPieceKindDto,
    pub text: String,
}

impl From<DiffPiece> for AuditDiffPieceDto {
    fn from(piece: DiffPiece) -> Self {
        let kind = match piece.kind {
            DiffPieceKind::Same => AuditDiffPieceKindDto::Same,
            DiffPieceKind::Added => AuditDiffPieceKindDto::Added,
            DiffPieceKind::Removed => AuditDiffPieceKindDto::Removed,
        };
        Self { kind, text: piece.text }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditEntry)]
pub struct AuditEntryDto {
    pub id: Uuid,
    /// UTC milliseconds.
    pub created_at: i64,
    /// `created_at` in the request's timezone, such as "12 Mar 2027, 14:05".
    pub created_label: String,
    pub actor: UserRefDto,
    pub action: AuditActionDto,
    /// What was done, to show after the actor's name: "edited item", "joined the team".
    pub phrase: String,
    /// Whether the entity's label goes after `phrase`. `false` when the entry is about the actor themselves.
    pub names_entity: bool,
    pub entity: AuditEntityDto,
    /// The changed fields, in the order the entity's form shows them. Names are the current ones.
    pub changes: Vec<AuditChangeDto>,
    /// The change as recorded, with IDs rather than names: `{"field": {"before": …, "after": …}}` for edits, the
    /// values set for creations.
    #[schema(value_type = Object)]
    pub diff: serde_json::Value,
    /// The run an agent made the change in; null for a person's own change.
    #[serde(default)]
    #[schema(required = true)]
    pub run: Option<AuditRunDto>,
    /// Where the change came from: `jira` for one the Jira sync brought back; null for an ordinary change.
    #[serde(default)]
    #[schema(required = true)]
    pub source: Option<AuditSourceDto>,
}

/// Where a change came from, when not from a person or an agent in the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = AuditSource)]
pub enum AuditSourceDto {
    Jira,
}

impl From<AuditSource> for AuditSourceDto {
    fn from(source: AuditSource) -> Self {
        match source {
            AuditSource::Jira => Self::Jira,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditRun)]
pub struct AuditRunDto {
    pub id: Uuid,
    /// The item the run worked on, with the heap it is in now; null when the caller can't view that heap.
    #[serde(default)]
    #[schema(required = true)]
    pub item: Option<crate::common::ItemOriginDto>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AuditLog)]
pub struct AuditLogDto {
    /// Newest first.
    pub entries: Vec<AuditEntryDto>,
    /// Pass as `cursor` for the next page; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// Which part of the history across heaps to read (`GET /me/audit`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AcrossHeapsAuditQuery {
    /// Only the heaps of this team, by its slug. A team you aren't in is `not_found`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// `next_cursor` from the previous page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Page size, 1 to 200. Defaults to 50.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// A page of what happened in all the caller's heaps.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AcrossHeapsAudit)]
pub struct AcrossHeapsAuditDto {
    /// Newest first.
    pub entries: Vec<AcrossHeapsAuditEntryDto>,
    /// Pass as `cursor` for the next page; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// An entry of the history across heaps.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AcrossHeapsAuditEntry)]
pub struct AcrossHeapsAuditEntryDto {
    /// The heap the entry was made in, and its team.
    pub heap: ItemHeapDto,
    /// The entry as its heap's history gives it.
    pub entry: AuditEntryDto,
}
