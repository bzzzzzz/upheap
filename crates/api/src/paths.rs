//! The handles in a path (`/teams/{team}/heaps/{heap}/items/{item}`), found for the caller (architecture.md, Handles).
//!
//! Each extractor authenticates first, so a caller who isn't signed in gets `401` before anything else. A handle
//! that isn't well formed names nothing, so it is `404` like one nobody has.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use domain::InviteLinkId;
use domain::UserId;
use domain::document::{DocumentCommentNumber, DocumentNumber, VersionNumber};
use domain::handle::{Handle, ItemKey};
use domain::question::QuestionNumber;
use domain::step::StepNumber;
use domain::validation::Field;
use domain::{ItemId, TeamId};
use serde::Deserialize;
use service::handles::HeapRef;
use service::{Principal, ServiceError};
use utoipa::IntoParams;
use uuid::Uuid;

use crate::extract::{ApiPath, CurrentUser};
use crate::{ApiError, AppState};

/// `{team}`, for documenting paths as well as reading them.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct TeamParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct HeapParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct ItemParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct StepParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
    /// The step's number within its item: a positive integer, given when the step was added.
    #[param(example = 3)]
    step: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct QuestionParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
    /// The question's number within its item: a positive integer, given when the question was asked.
    #[param(example = 2)]
    question: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct DocumentParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
    /// The document's number within its item: a positive integer, given when the document was published.
    #[param(example = 1)]
    document: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct MemberParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The user's username, which needn't be a member's.
    #[param(example = "eugene")]
    username: String,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct InviteLinkParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The invite link's `id`, from the list.
    id: String,
}

/// `{team}`: a team the caller belongs to.
pub(crate) struct TeamPath {
    pub principal: Principal,
    pub team_id: TeamId,
}

impl FromRequestParts<AppState> for TeamPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<TeamParams>::from_request_parts(parts, state).await?;
        let team_id = state.services.resolve_team(principal, &handle(&params.team)?).await?;
        Ok(Self { principal, team_id })
    }
}

/// `{team}/heaps/{heap}`: a heap of a team the caller belongs to.
pub(crate) struct HeapPath {
    pub principal: Principal,
    pub heap: HeapRef,
}

impl FromRequestParts<AppState> for HeapPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<HeapParams>::from_request_parts(parts, state).await?;
        let heap = state
            .services
            .resolve_heap(principal, &handle(&params.team)?, &handle(&params.heap)?)
            .await?;
        Ok(Self { principal, heap })
    }
}

/// `{team}/heaps/{heap}/items/{item}`: an item, by its key, of a heap of a team the caller belongs to.
pub(crate) struct ItemPath {
    pub principal: Principal,
    pub item_id: ItemId,
}

impl FromRequestParts<AppState> for ItemPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<ItemParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        Ok(Self { principal, item_id })
    }
}

/// `{team}/heaps/{heap}/items/{item}/steps/{step}`: a step, by its number, of an item as [`ItemPath`] finds it. The
/// step itself isn't looked up here: whether the item has it is the service's to say, under the heap's lock.
pub(crate) struct StepPath {
    pub principal: Principal,
    pub item_id: ItemId,
    pub number: StepNumber,
}

impl FromRequestParts<AppState> for StepPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<StepParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        let number = StepNumber::parse(&params.step).ok_or(ServiceError::NotFound)?;
        Ok(Self {
            principal,
            item_id,
            number,
        })
    }
}

/// `{team}/heaps/{heap}/items/{item}/questions/{question}`: a question, by its number, of an item as [`ItemPath`]
/// finds it. The question itself isn't looked up here: whether the item has it is the service's to say, under the
/// heap's lock.
pub(crate) struct QuestionPath {
    pub principal: Principal,
    pub item_id: ItemId,
    pub number: QuestionNumber,
}

impl FromRequestParts<AppState> for QuestionPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<QuestionParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        let number = QuestionNumber::parse(&params.question).ok_or(ServiceError::NotFound)?;
        Ok(Self {
            principal,
            item_id,
            number,
        })
    }
}

/// `{team}/heaps/{heap}/items/{item}/documents/{document}`: a document, by its number, of an item as [`ItemPath`]
/// finds it. The document itself isn't looked up here: whether the item has it is the service's to say.
pub(crate) struct DocumentPath {
    pub principal: Principal,
    pub item_id: ItemId,
    pub number: DocumentNumber,
}

impl FromRequestParts<AppState> for DocumentPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<DocumentParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        let number = DocumentNumber::parse(&params.document).ok_or(ServiceError::NotFound)?;
        Ok(Self {
            principal,
            item_id,
            number,
        })
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct DocumentBlockParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
    /// The document's number within its item: a positive integer, given when the document was published.
    #[param(example = 1)]
    document: String,
    /// The version's number within its document: a positive integer.
    #[param(example = 1)]
    version: String,
    /// The block's key in that version, as in the version's `blocks`.
    #[param(example = "3f2a9c04b1de")]
    key: String,
}

/// `{team}/heaps/{heap}/items/{item}/documents/{document}/versions/{version}/blocks/{key}`: a block of a version of a
/// document, as [`ItemPath`] finds the item. Neither the document, the version nor the block is looked up here:
/// whether they exist is the service's to say.
pub(crate) struct DocumentBlockPath {
    pub principal: Principal,
    pub item_id: ItemId,
    pub number: DocumentNumber,
    pub version: VersionNumber,
    pub key: String,
}

impl FromRequestParts<AppState> for DocumentBlockPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<DocumentBlockParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        let number = DocumentNumber::parse(&params.document).ok_or(ServiceError::NotFound)?;
        let version = VersionNumber::parse(&params.version).ok_or(ServiceError::NotFound)?;
        Ok(Self {
            principal,
            item_id,
            number,
            version,
            key: params.key,
        })
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct ImageParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
    /// The image's SHA-256, as 64 lowercase hex characters: what follows `image:` in its address.
    sha: String,
}

/// `{team}/heaps/{heap}/items/{item}/images/{sha}`: an image of an item, by its hash, of an item as [`ItemPath`] finds
/// it. The image itself isn't looked up here: whether the item has it is the service's to say.
pub(crate) struct ImagePath {
    pub principal: Principal,
    pub item_id: ItemId,
    pub sha: String,
}

impl FromRequestParts<AppState> for ImagePath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<ImageParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        Ok(Self {
            principal,
            item_id,
            sha: params.sha,
        })
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct DocumentCommentParams {
    /// The team's slug.
    #[param(example = "my-team")]
    team: String,
    /// The heap's slug, unique within the team.
    #[param(example = "backlog")]
    heap: String,
    /// The item's key, unique within the heap.
    #[param(example = "k3x9a")]
    item: String,
    /// The document's number within its item: a positive integer, given when the document was published.
    #[param(example = 1)]
    document: String,
    /// The comment's number within its document: a positive integer, given when the comment was added.
    #[param(example = 3)]
    comment: String,
}

/// `{team}/heaps/{heap}/items/{item}/documents/{document}/comments/{comment}`: a comment of a document, by its
/// number. Neither the document nor the comment is looked up here: whether they exist is the service's to say.
pub(crate) struct DocumentCommentPath {
    pub principal: Principal,
    pub item_id: ItemId,
    pub number: DocumentNumber,
    pub comment: DocumentCommentNumber,
}

impl FromRequestParts<AppState> for DocumentCommentPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<DocumentCommentParams>::from_request_parts(parts, state).await?;
        let key = ItemKey::parse(&params.item).map_err(|_| ServiceError::NotFound)?;
        let item_id = state
            .services
            .resolve_item(principal, &handle(&params.team)?, &handle(&params.heap)?, key)
            .await?;
        let number = DocumentNumber::parse(&params.document).ok_or(ServiceError::NotFound)?;
        let comment = DocumentCommentNumber::parse(&params.comment).ok_or(ServiceError::NotFound)?;
        Ok(Self {
            principal,
            item_id,
            number,
            comment,
        })
    }
}

/// `{team}/members/{username}`: a team the caller belongs to, and a user, who may or may not be a member. Only team
/// management names members.
pub(crate) struct MemberPath {
    pub principal: Principal,
    pub team_id: TeamId,
    pub user_id: UserId,
}

impl FromRequestParts<AppState> for MemberPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<MemberParams>::from_request_parts(parts, state).await?;
        let (team_id, user_id) = state
            .services
            .resolve_member(principal, &handle(&params.team)?, &handle(&params.username)?)
            .await?;
        Ok(Self {
            principal,
            team_id,
            user_id,
        })
    }
}

/// `{team}/invite-links/{id}`: a team the caller belongs to, and the id of one of its invite links, which may not
/// exist. Only team management names invite links.
pub(crate) struct InviteLinkPath {
    pub principal: Principal,
    pub team_id: TeamId,
    pub link_id: InviteLinkId,
}

impl FromRequestParts<AppState> for InviteLinkPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<InviteLinkParams>::from_request_parts(parts, state).await?;
        let team_id = state.services.resolve_team(principal, &handle(&params.team)?).await?;
        let link_id = Uuid::parse_str(&params.id)
            .map(InviteLinkId::from_uuid)
            .map_err(|_| ServiceError::NotFound)?;
        Ok(Self {
            principal,
            team_id,
            link_id,
        })
    }
}

pub(crate) fn handle(raw: &str) -> Result<Handle, ServiceError> {
    Handle::parse(raw, Field::Slug).map_err(|_| ServiceError::NotFound)
}
