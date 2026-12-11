//! The one place where errors become HTTP responses.
//!
//! Every [`ServiceError`] variant is matched exhaustively, so a new variant doesn't compile until it has a
//! status and a code. Clients branch on `code`, never on `title` or `detail`.

use api_types::common::HeapSummaryDto;
use api_types::oauth::RevokeReasonDto;
use api_types::problem::{MergeReachDto, ParameterMergeReachDto};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use domain::ValidationError;
use domain::comment::CommentError;
use domain::email_change::EmailChangeLinkError;
use domain::heap::HeapParentError;
use domain::invite_link::InviteLinkError;
use domain::item::ItemError;
use domain::oauth::AuthorizationError;
use domain::parameter::ParameterError;
use domain::password_reset::ResetLinkError;
use domain::question::QuestionError;
use domain::ranking::PlaceError;
use domain::run::{RunError, RunForbidden};
use domain::step::StepError;
use domain::team::{Role, TeamError};
use domain::turn::TurnError;
use domain::validation::Field;
use service::ServiceError;
use store_error::StoreErrorKind;

pub(crate) use api_types::problem::Problem;

use crate::parameters::to_parameter_merge_reach_dto;
use crate::request_id::current_request_id;
use crate::tags::to_merge_reach_dto;

/// Why a request failed.
#[derive(Debug)]
pub enum ApiError {
    Service(ServiceError),
    /// The request was malformed: unparsable JSON, query or path.
    BadRequest {
        code: &'static str,
        detail: String,
    },
    /// A write needs an `If-Match` header with the expected version.
    VersionRequired,
    /// A state-changing request came without the CSRF header.
    CsrfHeaderMissing,
    /// The `Authorization` header holds no bearer token, or one that is unknown, expired or revoked.
    BearerRejected,
    /// Behind a sign-on proxy, the request has no header with the person's ID token, or one that isn't text.
    ProxyAuthMissing,
    NoSuchRoute,
    /// An uploaded image is over the operator's limit.
    ImageTooLarge,
    /// A state the code should never reach, such as a value it built that a header can't carry. Answers `internal`;
    /// the reason is logged, not sent.
    Internal(&'static str),
    /// A service error caused by one query parameter or body field, which the problem names as its `field`.
    InField {
        error: ServiceError,
        field: &'static str,
    },
}

impl From<ServiceError> for ApiError {
    fn from(err: ServiceError) -> Self {
        Self::Service(err)
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        Self::BadRequest {
            code: "invalid_body",
            detail: rejection.body_text(),
        }
    }
}

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        Self::BadRequest {
            code: "invalid_query",
            detail: rejection.body_text(),
        }
    }
}

impl From<PathRejection> for ApiError {
    fn from(_: PathRejection) -> Self {
        // A malformed ID can't name anything that exists.
        Self::NoSuchRoute
    }
}

/// Error responses fall into these categories, and each category has a log level.
enum Category {
    Caller,
    Permission,
    Conflict,
    Dependency,
    Unexpected,
}

struct Classified {
    status: StatusCode,
    code: &'static str,
    title: String,
    field: Option<&'static str>,
    hint: Option<String>,
    item_key: Option<String>,
    highest: Option<String>,
    merge_reach: Option<MergeReachDto>,
    parameter_merge_reach: Option<ParameterMergeReachDto>,
    descendants: Option<Vec<HeapSummaryDto>>,
    /// Why a token was revoked, on `token_revoked`.
    reason: Option<RevokeReasonDto>,
    category: Category,
}

fn classify(err: &ApiError) -> Classified {
    let simple = |status, code, title: &str, category| Classified {
        status,
        code,
        title: title.to_owned(),
        field: None,
        hint: None,
        item_key: None,
        highest: None,
        merge_reach: None,
        parameter_merge_reach: None,
        descendants: None,
        reason: None,
        category,
    };
    match err {
        ApiError::BadRequest { code, detail } => simple(StatusCode::BAD_REQUEST, code, detail, Category::Caller),
        ApiError::InField { error, field } => Classified {
            field: Some(field),
            ..classify_service(error)
        },
        ApiError::VersionRequired => simple(
            StatusCode::PRECONDITION_REQUIRED,
            "version_required",
            "Send the expected version in an If-Match header",
            Category::Caller,
        ),
        ApiError::CsrfHeaderMissing => simple(
            StatusCode::FORBIDDEN,
            "csrf_header_missing",
            "State-changing requests need the X-CSRF-Protection header",
            Category::Caller,
        ),
        ApiError::BearerRejected => simple(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "The access token is invalid, expired or revoked",
            Category::Permission,
        ),
        ApiError::ProxyAuthMissing => simple(
            StatusCode::UNAUTHORIZED,
            "proxy_auth_missing",
            "The sign-on proxy sent no ID token",
            Category::Permission,
        ),
        ApiError::NoSuchRoute => simple(StatusCode::NOT_FOUND, "not_found", "Not found", Category::Permission),
        ApiError::ImageTooLarge => Classified {
            field: Some(Field::Image.as_str()),
            ..simple(
                StatusCode::PAYLOAD_TOO_LARGE,
                "image_too_large",
                "The image is larger than this server takes",
                Category::Caller,
            )
        },
        ApiError::Internal(_) => unexpected(),
        ApiError::Service(err) => classify_service(err),
    }
}

fn classify_service(err: &ServiceError) -> Classified {
    let simple = |status, code, category| Classified {
        status,
        code,
        title: err.to_string(),
        field: None,
        hint: None,
        item_key: None,
        highest: None,
        merge_reach: None,
        parameter_merge_reach: None,
        descendants: None,
        reason: None,
        category,
    };
    match err {
        ServiceError::Invalid(invalid) => classify_validation(invalid),
        ServiceError::NotFound => simple(StatusCode::NOT_FOUND, "not_found", Category::Permission),
        // Every member holds the other permissions, so a refusal is for one only an admin holds: say so.
        ServiceError::Forbidden(permission) if !permission.is_granted_to(Role::Member) => Classified {
            title: "Only an admin of the team can do this".to_owned(),
            ..simple(StatusCode::FORBIDDEN, "forbidden", Category::Permission)
        },
        ServiceError::Forbidden(_) => simple(StatusCode::FORBIDDEN, "forbidden", Category::Permission),
        ServiceError::Unauthenticated => simple(StatusCode::UNAUTHORIZED, "unauthenticated", Category::Permission),
        ServiceError::TokenRevoked { reason } => Classified {
            title: "The token was revoked".to_owned(),
            reason: reason.map(RevokeReasonDto::from),
            ..simple(StatusCode::UNAUTHORIZED, "token_revoked", Category::Permission)
        },
        ServiceError::TokenExpired => Classified {
            title: "The token has expired".to_owned(),
            ..simple(StatusCode::UNAUTHORIZED, "token_expired", Category::Permission)
        },
        ServiceError::AccountDeactivated => simple(StatusCode::FORBIDDEN, "account_deactivated", Category::Permission),
        ServiceError::AccountTurnedOff => simple(StatusCode::FORBIDDEN, "account_turned_off", Category::Permission),
        ServiceError::AccountProviderManaged => {
            simple(StatusCode::CONFLICT, "account_provider_managed", Category::Conflict)
        }
        ServiceError::AddressConfirmed => simple(StatusCode::CONFLICT, "address_confirmed", Category::Conflict),
        ServiceError::OwnAccount => simple(StatusCode::CONFLICT, "own_account", Category::Conflict),
        ServiceError::ProxyAuthInvalid => simple(StatusCode::UNAUTHORIZED, "proxy_auth_invalid", Category::Permission),
        ServiceError::ProxyAccountNeeded => {
            simple(StatusCode::UNAUTHORIZED, "proxy_account_needed", Category::Permission)
        }
        ServiceError::ProxyIssuerUnavailable => simple(
            StatusCode::SERVICE_UNAVAILABLE,
            "proxy_issuer_unavailable",
            Category::Dependency,
        ),
        ServiceError::ProxySignInRefused(reason) => simple(StatusCode::FORBIDDEN, reason.code(), Category::Permission),
        ServiceError::EmailNotConfirmed => simple(StatusCode::FORBIDDEN, "email_not_confirmed", Category::Permission),
        ServiceError::InvalidCredentials => {
            simple(StatusCode::UNAUTHORIZED, "invalid_credentials", Category::Permission)
        }
        ServiceError::WrongPassword => Classified {
            field: Some(Field::CurrentPassword.as_str()),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "wrong_password", Category::Caller)
        },
        ServiceError::TooManySignInAttempts { .. }
        | ServiceError::TooManyResetRequests { .. }
        | ServiceError::TooManyAddressChanges { .. } => {
            simple(StatusCode::TOO_MANY_REQUESTS, "too_many_attempts", Category::Permission)
        }
        ServiceError::Busy { .. } => simple(StatusCode::SERVICE_UNAVAILABLE, "busy", Category::Dependency),
        ServiceError::EmailTaken => Classified {
            field: Some(Field::Email.as_str()),
            ..simple(StatusCode::CONFLICT, "email_taken", Category::Conflict)
        },
        ServiceError::HandleTaken { field, hint } => Classified {
            field: Some(field.as_str()),
            hint: hint.as_ref().map(|hint| hint.to_string()),
            ..simple(StatusCode::CONFLICT, "handle_taken", Category::Conflict)
        },
        ServiceError::Authorization(error) => classify_authorization(error, simple),
        // Only the token endpoint refuses grants, in its own format (`oauth::OAuthRefusal`); this is for any other.
        ServiceError::InvalidGrant(_) => simple(StatusCode::BAD_REQUEST, "invalid_grant", Category::Caller),
        ServiceError::RegistrationClosed => simple(StatusCode::FORBIDDEN, "registration_closed", Category::Permission),
        ServiceError::PasswordSignInOff { .. } => {
            simple(StatusCode::FORBIDDEN, "password_sign_in_off", Category::Permission)
        }
        ServiceError::HeapArchived { .. } => simple(StatusCode::CONFLICT, "heap_archived", Category::Conflict),
        ServiceError::HeapNotAgents { .. } => simple(StatusCode::CONFLICT, "heap_not_agents", Category::Conflict),
        ServiceError::ItemHeld { key, .. } => Classified {
            item_key: Some(key.to_string()),
            ..simple(StatusCode::CONFLICT, "item_held", Category::Conflict)
        },
        ServiceError::ItemChanged { changed_at, .. } => Classified {
            field: Some("changed_at"),
            hint: Some(changed_at.as_millis().to_string()),
            ..simple(StatusCode::CONFLICT, "item_changed", Category::Conflict)
        },
        ServiceError::HeapParent(HeapParentError::Archived) => {
            simple(StatusCode::CONFLICT, "parent_archived", Category::Conflict)
        }
        ServiceError::HeapParent(HeapParentError::Cycle) => {
            simple(StatusCode::CONFLICT, "parent_cycle", Category::Conflict)
        }
        ServiceError::HeapParent(HeapParentError::TooDeep) => {
            simple(StatusCode::CONFLICT, "heap_tree_too_deep", Category::Conflict)
        }
        ServiceError::TooManyHeaps => simple(StatusCode::CONFLICT, "too_many_heaps", Category::Conflict),
        ServiceError::TooManyDocuments => simple(StatusCode::CONFLICT, "too_many_documents", Category::Conflict),
        ServiceError::TooManyVersions => simple(StatusCode::CONFLICT, "too_many_versions", Category::Conflict),
        ServiceError::TooManyItemImages { .. } => {
            simple(StatusCode::CONFLICT, "too_many_item_images", Category::Conflict)
        }
        ServiceError::ItemImagesTooLarge { .. } => {
            simple(StatusCode::CONFLICT, "item_images_too_large", Category::Conflict)
        }
        ServiceError::TooManyPersonalTokens { .. } => {
            simple(StatusCode::CONFLICT, "too_many_personal_tokens", Category::Conflict)
        }
        ServiceError::TooManyAgents { .. } => simple(StatusCode::CONFLICT, "too_many_agents", Category::Conflict),
        ServiceError::TokenExpiryNotOffered => simple(
            StatusCode::UNPROCESSABLE_ENTITY,
            "token_expiry_not_offered",
            Category::Caller,
        ),
        ServiceError::HeapFull => simple(StatusCode::CONFLICT, "heap_full", Category::Conflict),
        ServiceError::HeapParent(HeapParentError::Missing) => {
            simple(StatusCode::CONFLICT, "heap_needs_parent", Category::Conflict)
        }
        ServiceError::RootHeapFixed => simple(StatusCode::CONFLICT, "root_heap_fixed", Category::Conflict),
        ServiceError::HeapHasDescendants { heaps } => Classified {
            descendants: Some(heaps.iter().map(HeapSummaryDto::from).collect()),
            ..simple(StatusCode::CONFLICT, "heap_has_descendants", Category::Conflict)
        },
        ServiceError::HeapParentArchived => simple(StatusCode::CONFLICT, "unarchive_parent_first", Category::Conflict),
        ServiceError::VersionConflict { .. } => simple(StatusCode::CONFLICT, "version_conflict", Category::Conflict),
        ServiceError::Item(ItemError::Closed { .. }) => simple(StatusCode::CONFLICT, "item_closed", Category::Conflict),
        ServiceError::Item(ItemError::ReopenWindowExpired { .. }) => {
            simple(StatusCode::CONFLICT, "reopen_window_expired", Category::Conflict)
        }
        ServiceError::Item(ItemError::KindChangeNotAllowed { .. }) => Classified {
            field: Some("kind"),
            ..simple(StatusCode::CONFLICT, "kind_change_not_allowed", Category::Conflict)
        },
        ServiceError::Item(ItemError::StageNeedsTask { .. }) => Classified {
            field: Some("stage"),
            ..simple(StatusCode::CONFLICT, "stage_needs_task", Category::Conflict)
        },
        ServiceError::Item(ItemError::ReminderNeedsDate { .. }) => Classified {
            field: Some("due"),
            ..simple(
                StatusCode::UNPROCESSABLE_ENTITY,
                "reminder_needs_date",
                Category::Caller,
            )
        },
        ServiceError::Item(ItemError::BecameNeedsSplit { .. }) => Classified {
            field: Some("state"),
            ..simple(StatusCode::CONFLICT, "became_needs_split", Category::Conflict)
        },
        ServiceError::Item(ItemError::BecameNeedsNote { .. }) => {
            simple(StatusCode::CONFLICT, "became_needs_note", Category::Conflict)
        }
        ServiceError::OriginNotInHeap { .. } => Classified {
            field: Some("origin"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "origin_not_in_heap", Category::Caller)
        },
        ServiceError::StepTaskNotInHeap { .. } => Classified {
            field: Some("task_id"),
            ..simple(
                StatusCode::UNPROCESSABLE_ENTITY,
                "step_task_not_in_heap",
                Category::Caller,
            )
        },
        ServiceError::OriginNotANote { .. } => Classified {
            field: Some("origin"),
            ..simple(StatusCode::CONFLICT, "origin_not_a_note", Category::Conflict)
        },
        ServiceError::OriginClosed { .. } => Classified {
            field: Some("origin"),
            ..simple(StatusCode::CONFLICT, "origin_closed", Category::Conflict)
        },
        ServiceError::NothingMade { .. } => simple(StatusCode::CONFLICT, "nothing_made", Category::Conflict),
        ServiceError::Step(StepError::NeedsTask { .. }) => {
            simple(StatusCode::CONFLICT, "steps_need_task", Category::Conflict)
        }
        ServiceError::Step(StepError::TooMany { .. }) => {
            simple(StatusCode::CONFLICT, "too_many_steps", Category::Conflict)
        }
        ServiceError::Step(StepError::AfterNotFound { .. }) => Classified {
            field: Some("after"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "step_not_in_item", Category::Caller)
        },
        ServiceError::Question(QuestionError::TooMany { .. }) => {
            simple(StatusCode::CONFLICT, "too_many_questions", Category::Conflict)
        }
        ServiceError::Question(QuestionError::Answered { .. }) => {
            simple(StatusCode::CONFLICT, "question_answered", Category::Conflict)
        }
        ServiceError::Question(QuestionError::Withdrawn { .. }) => {
            simple(StatusCode::CONFLICT, "question_withdrawn", Category::Conflict)
        }
        ServiceError::Question(QuestionError::NotOnTask { .. }) => {
            simple(StatusCode::CONFLICT, "question_needs_task", Category::Conflict)
        }
        ServiceError::Question(QuestionError::NeedsDoTurn { .. }) => {
            simple(StatusCode::CONFLICT, "question_needs_do_turn", Category::Conflict)
        }
        ServiceError::Question(QuestionError::ReviewOpen { .. }) => {
            simple(StatusCode::CONFLICT, "review_open", Category::Conflict)
        }
        ServiceError::Question(QuestionError::NotReadyToClose(_)) => {
            simple(StatusCode::CONFLICT, "not_ready_to_close", Category::Conflict)
        }
        ServiceError::Comment(CommentError::TooMany { .. }) => {
            simple(StatusCode::CONFLICT, "too_many_comments", Category::Conflict)
        }
        ServiceError::Turn(TurnError::AlreadyOpen { .. }) => {
            simple(StatusCode::CONFLICT, "turn_open", Category::Conflict)
        }
        ServiceError::Turn(TurnError::NotStuck { .. }) => {
            simple(StatusCode::CONFLICT, "turn_not_stuck", Category::Conflict)
        }
        ServiceError::Turn(TurnError::NeedsNoteOrTask { .. }) => {
            simple(StatusCode::CONFLICT, "turn_needs_note_or_task", Category::Conflict)
        }
        ServiceError::Turn(TurnError::NothingToRedo { .. }) => {
            simple(StatusCode::CONFLICT, "nothing_to_redo", Category::Conflict)
        }
        ServiceError::Run(RunError::Over) => simple(StatusCode::CONFLICT, "run_over", Category::Conflict),
        ServiceError::Run(RunError::NotEnded) => simple(StatusCode::CONFLICT, "run_not_ended", Category::Conflict),
        ServiceError::Run(RunError::ReviewTooLate) => {
            simple(StatusCode::CONFLICT, "review_too_late", Category::Conflict)
        }
        ServiceError::Run(RunError::ReviewStarted) => {
            simple(StatusCode::CONFLICT, "review_started", Category::Conflict)
        }
        ServiceError::Run(RunError::ReviewOver) => simple(StatusCode::CONFLICT, "review_over", Category::Conflict),
        ServiceError::Run(RunError::WatchWhileAsking) => {
            simple(StatusCode::CONFLICT, "watch_while_asking", Category::Conflict)
        }
        ServiceError::Run(RunError::UnshownComments(_)) => {
            simple(StatusCode::CONFLICT, "unshown_comments", Category::Conflict)
        }
        ServiceError::WatchOver => simple(StatusCode::CONFLICT, "watch_over", Category::Conflict),
        ServiceError::Run(RunError::CostRecorded) => {
            simple(StatusCode::CONFLICT, "run_cost_recorded", Category::Conflict)
        }
        // Every refusal of a run has a code of its own, and this one names the run's item in a field, so the CLI's
        // hint never has to read a message.
        ServiceError::Run(RunError::WrongItem { key }) => Classified {
            item_key: Some(key.to_string()),
            ..simple(StatusCode::FORBIDDEN, "run_wrong_item", Category::Permission)
        },
        ServiceError::Run(RunError::Forbidden(RunForbidden::Person)) => {
            simple(StatusCode::FORBIDDEN, "run_forbidden", Category::Permission)
        }
        ServiceError::Run(RunError::Forbidden(RunForbidden::Done)) => {
            simple(StatusCode::FORBIDDEN, "run_done_needs_review", Category::Permission)
        }
        ServiceError::Run(RunError::Forbidden(RunForbidden::AddReminder)) => {
            simple(StatusCode::FORBIDDEN, "run_add_reminder", Category::Permission)
        }
        ServiceError::Run(RunError::Forbidden(RunForbidden::AddNeedsContext)) => {
            simple(StatusCode::FORBIDDEN, "run_add_needs_context", Category::Permission)
        }
        ServiceError::Run(RunError::Forbidden(RunForbidden::AddSent)) => {
            simple(StatusCode::FORBIDDEN, "run_add_sent", Category::Permission)
        }
        ServiceError::Run(RunError::Forbidden(RunForbidden::NeedAboveOrigin { highest })) => Classified {
            highest: Some(highest.code().to_owned()),
            field: Some("need"),
            ..simple(StatusCode::FORBIDDEN, "run_need_above_origin", Category::Permission)
        },
        ServiceError::Run(RunError::Forbidden(RunForbidden::NeedAboveRunItem { highest })) => Classified {
            highest: Some(highest.code().to_owned()),
            field: Some("need"),
            ..simple(
                StatusCode::FORBIDDEN,
                "review_need_above_run_item",
                Category::Permission,
            )
        },
        ServiceError::Run(RunError::Forbidden(RunForbidden::BlockerNotMade)) => Classified {
            field: Some("blocked_by"),
            ..simple(StatusCode::FORBIDDEN, "run_blocker_not_made", Category::Permission)
        },
        ServiceError::NotReached(_) => simple(StatusCode::UNPROCESSABLE_ENTITY, "not_reached", Category::Caller),
        ServiceError::Question(QuestionError::StepNotFound { .. }) => Classified {
            field: Some("step"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "step_not_in_item", Category::Caller)
        },
        ServiceError::Item(ItemError::NotBlocked { .. }) => Classified {
            field: Some("blocked_by_item_id"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "item_not_blocked", Category::Caller)
        },
        ServiceError::BlockerNotInHeap { .. } => Classified {
            field: Some("blocked_by_item_id"),
            ..simple(
                StatusCode::UNPROCESSABLE_ENTITY,
                "blocker_not_in_heap",
                Category::Caller,
            )
        },
        ServiceError::BlockerClosed { .. } => Classified {
            field: Some("blocked_by_item_id"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "blocker_closed", Category::Caller)
        },
        ServiceError::BlockingCycle { .. } => Classified {
            field: Some("blocked_by_item_id"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "blocking_cycle", Category::Caller)
        },
        ServiceError::Place(PlaceError::AnchorNotRanked) => Classified {
            field: Some("anchor"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "anchor_not_ranked", Category::Caller)
        },
        ServiceError::Place(PlaceError::ItemNotRanked) => {
            simple(StatusCode::CONFLICT, "item_not_ranked", Category::Conflict)
        }
        ServiceError::Place(PlaceError::OutOfRange) => {
            simple(StatusCode::CONFLICT, "placement_out_of_range", Category::Conflict)
        }
        ServiceError::MoveTargetNotFound { .. } => Classified {
            field: Some("heap_id"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "heap_not_in_team", Category::Caller)
        },
        ServiceError::NoteHasHeaps { .. } => simple(StatusCode::CONFLICT, "note_has_heaps", Category::Conflict),
        ServiceError::TagNotInHeap { .. } => Classified {
            field: Some("tag_ids"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "tag_not_in_heap", Category::Caller)
        },
        ServiceError::TagNotInTeam { .. } => Classified {
            field: Some("tag_ids"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "tag_not_in_team", Category::Caller)
        },
        ServiceError::Team(TeamError::LastAdmin { .. }) => {
            simple(StatusCode::CONFLICT, "last_admin", Category::Conflict)
        }
        ServiceError::Team(TeamError::PersonalTeam { .. }) => {
            simple(StatusCode::CONFLICT, "personal_team", Category::Conflict)
        }
        ServiceError::Team(TeamError::GroupManaged { .. }) => {
            simple(StatusCode::CONFLICT, "team_group_managed", Category::Conflict)
        }
        ServiceError::InviteLink(InviteLinkError::Ended { .. }) => {
            simple(StatusCode::CONFLICT, "invite_link_ended", Category::Conflict)
        }
        ServiceError::InviteLink(InviteLinkError::Revoked { .. }) => {
            simple(StatusCode::CONFLICT, "invite_link_revoked", Category::Conflict)
        }
        ServiceError::ResetLink(ResetLinkError::Used) => {
            simple(StatusCode::CONFLICT, "reset_link_used", Category::Conflict)
        }
        ServiceError::ResetLink(ResetLinkError::Cancelled) => {
            simple(StatusCode::CONFLICT, "reset_link_cancelled", Category::Conflict)
        }
        ServiceError::ResetLink(ResetLinkError::Ended) => {
            simple(StatusCode::CONFLICT, "reset_link_ended", Category::Conflict)
        }
        ServiceError::EmailChangeLink(EmailChangeLinkError::Used) => {
            simple(StatusCode::CONFLICT, "email_change_used", Category::Conflict)
        }
        ServiceError::EmailChangeLink(EmailChangeLinkError::Cancelled) => {
            simple(StatusCode::CONFLICT, "email_change_cancelled", Category::Conflict)
        }
        ServiceError::EmailChangeLink(EmailChangeLinkError::Ended) => {
            simple(StatusCode::CONFLICT, "email_change_ended", Category::Conflict)
        }
        ServiceError::ConfirmationLink(EmailChangeLinkError::Used) => {
            simple(StatusCode::CONFLICT, "confirmation_link_used", Category::Conflict)
        }
        ServiceError::ConfirmationLink(EmailChangeLinkError::Cancelled) => {
            simple(StatusCode::CONFLICT, "confirmation_link_cancelled", Category::Conflict)
        }
        ServiceError::ConfirmationLink(EmailChangeLinkError::Ended) => {
            simple(StatusCode::CONFLICT, "confirmation_link_ended", Category::Conflict)
        }
        ServiceError::UserUnconfirmed { .. } => Classified {
            field: Some("user_id"),
            ..simple(StatusCode::CONFLICT, "user_unconfirmed", Category::Conflict)
        },
        // Says nothing of why: the person may have blocked the team.
        ServiceError::UserNotAddable { .. } => Classified {
            title: "This person can't be added to this team.".to_owned(),
            ..simple(StatusCode::CONFLICT, "user_not_addable", Category::Conflict)
        },
        ServiceError::UserNotFound { .. } => Classified {
            field: Some("user_id"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "user_not_found", Category::Caller)
        },
        ServiceError::SavedViewArchived { .. } => {
            simple(StatusCode::CONFLICT, "saved_view_archived", Category::Conflict)
        }
        ServiceError::TagNameTaken { .. } => Classified {
            field: Some("name"),
            ..simple(StatusCode::CONFLICT, "tag_name_taken", Category::Conflict)
        },
        ServiceError::TeamTagNameTaken { .. } => Classified {
            field: Some("name"),
            ..simple(StatusCode::CONFLICT, "tag_name_taken_by_team_tag", Category::Conflict)
        },
        ServiceError::TagMergeUnconfirmed { reach, .. } => Classified {
            merge_reach: Some(to_merge_reach_dto(reach)),
            ..simple(StatusCode::CONFLICT, "tag_merge_unconfirmed", Category::Conflict)
        },
        ServiceError::ParameterMergeUnconfirmed { reach } => Classified {
            parameter_merge_reach: Some(to_parameter_merge_reach_dto(reach)),
            ..simple(StatusCode::CONFLICT, "parameter_merge_unconfirmed", Category::Conflict)
        },
        ServiceError::Parameter(error) => classify_parameter(error, simple),
        ServiceError::ParameterNameTaken { .. } => Classified {
            field: Some("name"),
            ..simple(StatusCode::CONFLICT, "parameter_name_taken", Category::Conflict)
        },
        ServiceError::ParameterInUse { .. } => simple(StatusCode::CONFLICT, "parameter_in_use", Category::Conflict),
        ServiceError::OptionNotInHeap { .. } => Classified {
            field: Some("param"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "option_not_in_heap", Category::Caller)
        },
        ServiceError::OptionNotInTeam { .. } => Classified {
            field: Some("param"),
            ..simple(StatusCode::UNPROCESSABLE_ENTITY, "option_not_in_team", Category::Caller)
        },
        ServiceError::JiraEpicNotFound { .. } => simple(
            StatusCode::UNPROCESSABLE_ENTITY,
            "jira_epic_not_found",
            Category::Caller,
        ),
        ServiceError::JiraNotAnEpic { .. } => {
            simple(StatusCode::UNPROCESSABLE_ENTITY, "jira_not_an_epic", Category::Caller)
        }
        ServiceError::JiraUnavailable { .. } => {
            simple(StatusCode::BAD_GATEWAY, "jira_unavailable", Category::Dependency)
        }
        ServiceError::JiraNotLinked => simple(StatusCode::NOT_FOUND, "jira_not_linked", Category::Caller),
        ServiceError::JiraSyncRunning => simple(StatusCode::CONFLICT, "jira_sync_running", Category::Conflict),
        ServiceError::PasswordHashing(_) | ServiceError::BlockingTask(_) | ServiceError::RandomSource(_) => {
            unexpected()
        }
        ServiceError::Store(store) => match StoreErrorKind::of(store) {
            StoreErrorKind::Unavailable => Classified {
                status: StatusCode::SERVICE_UNAVAILABLE,
                code: "unavailable",
                title: "The database is unavailable; try again shortly".to_owned(),
                field: None,
                hint: None,
                item_key: None,
                highest: None,
                merge_reach: None,
                parameter_merge_reach: None,
                descendants: None,
                reason: None,
                category: Category::Dependency,
            },
            StoreErrorKind::Other => unexpected(),
        },
    }
}

fn classify_parameter(
    err: &ParameterError,
    simple: impl Fn(StatusCode, &'static str, Category) -> Classified,
) -> Classified {
    let (status, code, field, category) = match err {
        ParameterError::Archived { .. } => (StatusCode::CONFLICT, "parameter_archived", None, Category::Conflict),
        ParameterError::TooManyOptions { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "too_many_options",
            Some("options"),
            Category::Caller,
        ),
        ParameterError::OptionLabelTaken { .. } => (
            StatusCode::CONFLICT,
            "option_label_taken",
            Some("options"),
            Category::Conflict,
        ),
        ParameterError::OptionsMismatch { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "options_mismatch",
            Some("options"),
            Category::Caller,
        ),
        ParameterError::ReplacementRequired { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "replacement_required",
            Some("replacement_option_id"),
            Category::Caller,
        ),
        ParameterError::NotInHeap { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "parameter_not_in_heap",
            Some("parameter_values"),
            Category::Caller,
        ),
        ParameterError::OptionNotInParameter { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "option_not_in_parameter",
            Some("parameter_values"),
            Category::Caller,
        ),
    };
    Classified {
        field,
        ..simple(status, code, category)
    }
}

fn classify_authorization(
    err: &AuthorizationError,
    simple: impl Fn(StatusCode, &'static str, Category) -> Classified,
) -> Classified {
    let (code, field) = match err {
        AuthorizationError::ResponseTypeUnsupported => ("response_type_unsupported", "response_type"),
        AuthorizationError::ClientUnknown => ("client_unknown", "client_id"),
        AuthorizationError::RedirectUriInvalid => ("redirect_uri_invalid", "redirect_uri"),
        AuthorizationError::CodeChallengeInvalid => ("code_challenge_invalid", "code_challenge"),
        AuthorizationError::CodeChallengeMethodUnsupported => {
            ("code_challenge_method_unsupported", "code_challenge_method")
        }
        AuthorizationError::StateMissing => ("state_missing", "state"),
    };
    Classified {
        field: Some(field),
        ..simple(StatusCode::UNPROCESSABLE_ENTITY, code, Category::Caller)
    }
}

fn classify_validation(err: &ValidationError) -> Classified {
    let hint = match err {
        ValidationError::HandleInvalid { hint, .. } => hint.clone(),
        _ => None,
    };
    let (code, field) = match err {
        ValidationError::Empty { field } => ("field_empty", Some(field.as_str())),
        ValidationError::TooLong { field, .. } | ValidationError::TooManyBytes { field, .. } => {
            ("field_too_long", Some(field.as_str()))
        }
        ValidationError::TooShort { field, .. } => ("field_too_short", Some(field.as_str())),
        ValidationError::EmailInvalid => ("email_invalid", Some(Field::Email.as_str())),
        ValidationError::PasswordTooShort { .. } => ("password_too_short", Some(Field::Password.as_str())),
        ValidationError::PasswordTooLong { .. } => ("password_too_long", Some(Field::Password.as_str())),
        ValidationError::DueDateInvalid => ("due_date_invalid", Some("due")),
        ValidationError::ReminderNeedsDate => ("reminder_needs_date", Some("due")),
        ValidationError::TimestampOutOfRange => ("timestamp_out_of_range", None),
        ValidationError::TooManyTags { .. } => ("too_many_tags", Some("tag_ids")),
        ValidationError::TooManyOptions { .. } => ("too_many_options", Some("param")),
        ValidationError::WeightOutOfRange { .. } => ("weight_out_of_range", Some("weight")),
        ValidationError::PriorityOutOfRange { .. } => ("priority_out_of_range", Some("priority")),
        ValidationError::DuplicateParameter => ("duplicate_parameter", Some("parameters")),
        ValidationError::TagLinkedAndUnlinked => ("tag_linked_and_unlinked", Some("link")),
        ValidationError::DuplicateTag => ("duplicate_tag", Some("tag_order")),
        ValidationError::DuplicateLinkName => ("duplicate_link_name", Some("links")),
        ValidationError::LimitOutOfRange { .. } => ("limit_out_of_range", Some("limit")),
        ValidationError::SortParameterMismatch => ("sort_parameter_mismatch", Some("sort_parameter")),
        ValidationError::ValueUnknown { field } => ("value_unknown", Some(field.as_str())),
        ValidationError::FieldInvalid { field } => ("invalid_fields", Some(field.as_str())),
        ValidationError::FromNotOlder => ("invalid_fields", Some(Field::From.as_str())),
        ValidationError::HandleInvalid { field, .. } => ("invalid_handle", Some(field.as_str())),
        ValidationError::ItemKeyInvalid => ("invalid_item_key", None),
        ValidationError::MultipleLines { field } => ("field_not_single_line", Some(field.as_str())),
        ValidationError::ChoiceCount { .. } => ("choice_count_invalid", Some(Field::Choices.as_str())),
        ValidationError::ChoiceDuplicate => ("choice_duplicate", Some(Field::Choices.as_str())),
        ValidationError::NotAllowed { field } => ("field_not_allowed", Some(field.as_str())),
        ValidationError::UnsupportedImage => ("unsupported_image", Some(Field::Image.as_str())),
        ValidationError::TooManyImages { .. } => ("too_many_images", Some(Field::Source.as_str())),
        ValidationError::MissingImages { .. } => ("missing_image", Some(Field::Source.as_str())),
        ValidationError::TooManyBlocks { .. } => ("too_many_blocks", Some(Field::Source.as_str())),
        ValidationError::ChartInvalid { .. } => ("chart_invalid", Some(Field::Source.as_str())),
        ValidationError::HtmlTooLarge { .. } => ("html_too_large", Some(Field::Source.as_str())),
        ValidationError::UnknownVersion => ("unknown_version", Some(Field::Version.as_str())),
        ValidationError::UnknownBlock => ("unknown_block", Some(Field::Block.as_str())),
        ValidationError::PickOutOfRange
        | ValidationError::PickRepeated
        | ValidationError::PickNone
        | ValidationError::PickTooMany => ("pick_invalid", Some(Field::Picked.as_str())),
    };
    Classified {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code,
        title: err.to_string(),
        field,
        hint,
        item_key: None,
        highest: None,
        merge_reach: None,
        parameter_merge_reach: None,
        descendants: None,
        reason: None,
        category: Category::Caller,
    }
}

fn unexpected() -> Classified {
    Classified {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "internal",
        title: "Something went wrong on the server".to_owned(),
        field: None,
        hint: None,
        item_key: None,
        highest: None,
        merge_reach: None,
        parameter_merge_reach: None,
        descendants: None,
        reason: None,
        category: Category::Unexpected,
    }
}

/// The status and body this error answers with, logged by its category: an unexpected error at error level, with the
/// request ID in the body.
pub(crate) fn problem_of(err: &ApiError) -> (StatusCode, Problem) {
    let classified = classify(err);
    let request_id = match classified.category {
        Category::Unexpected => {
            tracing::error!(error = ?err, "request failed unexpectedly");
            current_request_id()
        }
        Category::Dependency => {
            tracing::warn!(error = ?err, "dependency unavailable");
            None
        }
        Category::Caller | Category::Permission | Category::Conflict => {
            tracing::debug!(code = classified.code, "request rejected");
            None
        }
    };
    let body = Problem {
        code: classified.code.to_owned(),
        title: classified.title,
        status: classified.status.as_u16(),
        field: classified.field.map(str::to_owned),
        hint: classified.hint,
        item_key: classified.item_key,
        highest: classified.highest,
        merge_reach: classified.merge_reach,
        parameter_merge_reach: classified.parameter_merge_reach,
        descendants: classified.descendants,
        reason: classified.reason,
        request_id,
    };
    (classified.status, body)
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, body) = problem_of(&self);
        let mut response = (status, [(header::CONTENT_TYPE, "application/problem+json")], Json(body)).into_response();
        if matches!(
            self,
            ApiError::BearerRejected
                | ApiError::Service(ServiceError::TokenRevoked { .. } | ServiceError::TokenExpired)
        ) {
            // RFC 6750 §3: says how to authenticate, and why this token didn't.
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                axum::http::HeaderValue::from_static("Bearer error=\"invalid_token\""),
            );
        }
        if let ApiError::Service(
            ServiceError::TooManySignInAttempts { retry_after }
            | ServiceError::TooManyResetRequests { retry_after }
            | ServiceError::TooManyAddressChanges { retry_after }
            | ServiceError::Busy { retry_after },
        ) = &self
        {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, retry_after.as_seconds_ceil().max(1).into());
        }
        response
    }
}

/// Fallback for unknown routes under `/api/v1`.
pub(crate) async fn not_found() -> ApiError {
    ApiError::NoSuchRoute
}

mod store_error {
    //! `api` doesn't depend on `store`; the service re-exports what is needed to classify storage failures.

    pub(super) enum StoreErrorKind {
        Unavailable,
        Other,
    }

    impl StoreErrorKind {
        pub(super) fn of(err: &service::StoreError) -> Self {
            match err {
                service::StoreError::Unavailable(_) => Self::Unavailable,
                service::StoreError::Duplicate(_)
                | service::StoreError::Database(_)
                | service::StoreError::CorruptRow { .. } => Self::Other,
            }
        }
    }
}
