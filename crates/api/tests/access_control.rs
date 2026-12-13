//! Every endpoint, called by every kind of caller and against an archived heap.
//!
//! The table below only says which permission each endpoint needs. Expected statuses are derived from
//! `Permission::is_granted_to`, the function the service checks, so the test and the roles table can't drift.
//! An endpoint in the OpenAPI document that is missing from the table fails `every_endpoint_is_in_the_table`.

mod common;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::fake_jira::FakeJira;
use common::{TestApp, TestResponse};
use domain::permission::Permission;
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};

const PASSWORD: &str = "a long test password";

/// The first bytes of a PNG, which is all an upload checks.
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

/// Who an endpoint is open to.
#[derive(Clone, Copy)]
enum Access {
    /// Anyone, signed in or not.
    Public,
    /// Anyone, but only on a server with an OpenID Connect provider. This one has none, so every caller gets
    /// `not_found`; `oidc.rs` tests the sign-in itself.
    Provider,
    /// Anyone, but only on a server with mail set up. This one has none, so every caller gets `not_found`;
    /// `password_reset.rs` tests the request itself.
    Mail,
    /// Any signed-in user, but only on a server with mail set up. This one has none, so every signed-in caller gets
    /// `not_found`; `email_change.rs` tests the request itself.
    SignedInWithMail,
    /// Any signed-in user; nothing is scoped to a team.
    SignedIn,
    /// Any signed-in user, on a row of their own. The target is a row nobody has, so every signed-in caller gets
    /// `not_found`; `notifications.rs` tests the endpoint itself.
    SignedInOwnRow,
    /// Operators only. Nobody here is one, so every signed-in caller gets `not_found`; `operators.rs` tests the
    /// endpoints themselves.
    Operator,
    /// Members of the heap's team holding `permission`. Writes are refused while the heap is archived.
    Heap { permission: Permission, writes: bool },
    /// Members of the team holding `permission`.
    Team { permission: Permission },
    /// Callers holding `permission` in some shared team. The outsider holds it only in their personal team.
    SharedTeam { permission: Permission },
    /// A run of the caller's own. Anyone signed in may call it, but a run belongs to the user who claimed it, so
    /// the outsider, who can't claim in the shared heap, finds none.
    OwnRun,
}

/// What a request needs to exist before it is sent.
#[derive(Clone, Copy)]
enum Target {
    Nothing,
    /// The text to search for, in the query.
    Search,
    Heap,
    /// The shared heap, with its version for `If-Match`.
    HeapVersion,
    /// A heap of its own, so archiving it leaves the shared heap alone.
    FreshHeap,
    /// The shared heap, linked to the fake Jira's epic.
    LinkedHeap,
    OpenItem,
    ClosedItem,
    /// An open item in the shared heap, and a second heap of the team to move it to, in the request's body.
    ItemAndSecondHeap,
    /// An open item in the shared heap, and a second heap of the team to move it to, both in the request's body.
    ItemsAndSecondHeap,
    /// An open item in `{item}`, and another open item of the heap, whose ID the body names as the anchor.
    ItemAndAnchor,
    /// A task with one step, in `{item}` and `{step}`, with the step's version for `If-Match`.
    TaskWithStep,
    /// An item with one open question, in `{item}` and `{question}`, with the question's version for `If-Match`.
    ItemWithQuestion,
    /// An open note with a task made from it, in `{item}`.
    NoteWithTaskMade,
    /// An item with one published document, in `{item}` and `{document}`.
    ItemWithDocument,
    /// An item with one published document of two versions, in `{item}` and `{document}`.
    ItemWithTwoVersions,
    /// An item with one published document with one comment, in `{item}`, `{document}` and `{comment}`.
    ItemWithDocumentComment,
    /// An item with one published document whose one block is an `html` block, in `{item}`, `{document}`, `{version}`
    /// and `{key}`.
    ItemWithHtmlBlock,
    /// An item with one uploaded image, in `{item}` and `{sha}`.
    ItemWithImage,
    /// An open note in `{item}`, and an open task of the heap, whose ID the body names.
    NoteAndTask,
    /// An open note of the heap, whose ID the body names as the origin of a new heap.
    NoteForHeap,
    /// An agent of the caller's, made by a claim that names it, in `{agent}`.
    OwnAgent,
    Tag,
    /// A tag of the shared team, with its version for `If-Match`.
    TeamTag,
    /// A saved view of the shared heap, with its version for `If-Match`.
    SavedView,
    /// A parameter of the shared heap with two options, with its version for `If-Match`.
    Parameter,
    /// The first option of a new parameter of the shared heap.
    ParameterOption,
    /// A parameter of the shared heap, and the token that confirms making it a team parameter, in the query.
    ParameterToMakeTeam,
    /// A parameter of the shared team with two options, with its version for `If-Match`.
    TeamParameter,
    /// A parameter of the shared team that the shared heap uses.
    UsedTeamParameter,
    /// The first option of a new parameter of the shared team.
    TeamParameterOption,
    /// A session of its own, so signing out doesn't end the caller's shared session.
    FreshSession,
    /// An account of its own, signed in when the caller is, so a request that replaces the caller's session (a
    /// password change) doesn't end the caller's shared one.
    OwnAccount,
    /// An account's ID in `{user_id}`.
    AnAccount,
    /// The shared team, with its version for `If-Match`.
    Team,
    /// A new user, added to the shared team as a member, in `{username}`.
    ExtraMember,
    /// A new user who isn't in the shared team yet, for the request body.
    NewUser,
    /// A team of its own with a second admin, which the admin and the member of the shared team also belong to, so
    /// they can leave it without leaving the shared team or being its last admin.
    FreshTeam,
    /// A working invite link of the shared team, made by its admin, in `{id}`.
    InviteLink,
    /// A working invite link of a team of its own, made by a new admin none of the callers know, so every caller is a
    /// newcomer to it and joining leaves the shared team alone. Its token is in `{token}`.
    ForeignInviteLink,
    /// A working password reset link of an account of its own, in `{token}`, so resetting it ends none of the callers'
    /// sign-ins.
    ResetLink,
    /// A working email confirmation link of an account of its own, in `{token}`, so confirming it signs in none of
    /// the callers.
    ConfirmationLink,
    /// The caller's own user, with its version for `If-Match`.
    Me,
    /// A sign-in of the CLI as the caller, in `{id}`.
    SignIn,
    /// A personal token of the caller, in `{id}`.
    PersonalToken,
    /// A team the caller never blocked, by its ID, in `{team}`.
    TeamBlock,
    /// A notification nobody has, in `{notification}`.
    Notification,
    /// A lookup text in the query string.
    UserQuery,
    /// The CLI's authorization request in the query string.
    AuthorizationQuery,
    /// An authorization code the shared team's admin approved for the CLI.
    AuthorizationCode,
    /// The shared heap in the query string, as the agent's queue takes its heaps.
    Queue,
    /// An item with an open turn in the shared heap, so the queue has something to claim.
    Claimable,
    /// An item whose turn is stuck, in `{item}`.
    StuckItem,
    /// An item whose turn a run reached, in `{item}`: its changes can be asked.
    ReachedItem,
    /// A turn that watches a pull request, in `{turn}`.
    WatchingTurn,
    /// A run the caller claimed on an item that has a context, in `{run}`. A caller who can't claim gets a run ID
    /// nobody has.
    OwnRun,
    /// A run of the caller's that has ended, in `{run}`.
    EndedRun,
    /// A run of the caller's that has ended and has a review, in `{run}`.
    ReviewedRun,
}

/// The body a request carries.
#[derive(Clone, Copy)]
enum RequestBody {
    Empty,
    Registration,
    SignIn,
    /// A new address for an account that hasn't confirmed its own.
    ConfirmationAddress,
    /// A personal token's name.
    NewPersonalToken,
    /// The username step of a sign-in through the provider.
    OidcUsername,
    NewItem,
    Rename,
    /// The second heap of [`Target::ItemAndSecondHeap`], to move the item to.
    MoveItem,
    /// The other item of [`Target::ItemAndAnchor`], to place the item above.
    PlaceItem,
    /// The item and the second heap of [`Target::ItemsAndSecondHeap`], to move the item to.
    MoveItems,
    /// The task of [`Target::NoteAndTask`], to make the note a step of.
    NoteToStep,
    /// A heap made from the note of [`Target::NoteForHeap`], with a context.
    HeapFromNote,
    /// A step to add.
    NewStep,
    /// A step ticked.
    TickStep,
    /// A question to ask.
    NewQuestion,
    /// The reply to the target question, which has no choices.
    ReplyToQuestion,
    /// A comment to add.
    NewComment,
    /// A document, or a version of one, to publish.
    NewDocument,
    /// A PNG, as the raw body of an upload.
    NewImage,
    /// Sending an item to an agent, one state.
    SendToAgent,
    /// Asking for changes to a reached turn.
    RedoTurn,
    /// A claim over the shared heap.
    Claim,
    /// A run reaching its goal.
    Reached,
    HandBack,
    /// A run watching a pull request.
    Watch,
    /// What came while a pull request was watched.
    FireWatch,
    /// A run finishing.
    Finish,
    /// A tag name no other request used, since names are unique per heap.
    NewTag,
    RenameTag,
    /// A saved view that shows blocked items.
    NewView,
    /// A team, heap or saved view name.
    Name,
    /// A new context for the heap.
    HeapContext,
    /// A new list of links for the heap.
    HeapLinks,
    /// The key of the fake Jira's epic, to link the heap to.
    LinkEpic,
    /// A new need weight for the heap.
    Weights,
    /// A new priority for the heap.
    HeapPriority,
    /// A ranking preview with the stored weights.
    RankingPreview,
    /// A parameter name no other request used, since names are unique per heap.
    NewParameter,
    /// A label for a new option.
    NewOption,
    /// The target parameter's options, in reverse order.
    ArrangeOptions,
    /// The target option's replacement: the other option of its parameter.
    ArchiveOption,
    /// No tags.
    LinkTags,
    /// No tag to link or unlink.
    ChangeHeapTagLinks,
    /// The user from [`Target::NewUser`].
    AddMember,
    Promote,
    DisplayName,
    /// The way to open items.
    ItemOpening,
    /// The password of the account from [`Target::OwnAccount`], as both the current and the new one.
    ChangePassword,
    /// The new password for the account of [`Target::ResetLink`].
    NewPassword,
    /// The address to mail a reset link to.
    ResetRequest,
    /// A new address for the account of [`Target::OwnAccount`], and its password.
    EmailChange,
    /// The CLI's authorization request.
    Authorization,
    /// A form exchanging the code from [`Target::AuthorizationCode`], as the CLI sends it, without cookie or CSRF
    /// header.
    TokenExchange,
    /// A form revoking a token, as the CLI sends it.
    Revocation,
}

struct Endpoint {
    method: Method,
    /// Path under `/api/v1`, exactly as the OpenAPI document spells it.
    path: &'static str,
    access: Access,
    target: Target,
    body: RequestBody,
    /// Status of a successful call.
    success: StatusCode,
}

fn endpoints() -> Vec<Endpoint> {
    use Access::{
        Heap, Mail, Operator, Provider, Public, SharedTeam, SignedIn, SignedInOwnRow, SignedInWithMail, Team,
    };
    use Permission::{ConfigureHeap, EditItems, LeaveTeam, ManageHeaps, ManageTeam, ViewHeap, ViewTeam};
    let view = Heap {
        permission: ViewHeap,
        writes: false,
    };
    let edit = Heap {
        permission: EditItems,
        writes: true,
    };
    let manage_heap = |writes| Heap {
        permission: ManageHeaps,
        writes,
    };
    let configure = Heap {
        permission: ConfigureHeap,
        writes: true,
    };
    // Linking, unlinking and syncing need the owner of the server's Jira account, who is the shared team's admin,
    // and ConfigureHeap. An archived heap doesn't refuse them.
    let jira_owner = Heap {
        permission: ConfigureHeap,
        writes: false,
    };
    let team = |permission| Team { permission };
    let row = |method, path, access, target, body, success| Endpoint {
        method,
        path,
        access,
        target,
        body,
        success,
    };
    vec![
        row(
            Method::POST,
            "/auth/register",
            Public,
            Target::Nothing,
            RequestBody::Registration,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/auth/login",
            Public,
            Target::Nothing,
            RequestBody::SignIn,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/auth/confirmation-address",
            Mail,
            Target::Nothing,
            RequestBody::ConfirmationAddress,
            StatusCode::ACCEPTED,
        ),
        row(
            Method::POST,
            "/auth/logout",
            Public,
            Target::FreshSession,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/auth/oidc",
            Provider,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::NOT_FOUND,
        ),
        row(
            Method::GET,
            "/auth/oidc/start",
            Provider,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::NOT_FOUND,
        ),
        row(
            Method::GET,
            "/auth/oidc/callback",
            Provider,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::NOT_FOUND,
        ),
        row(
            Method::GET,
            "/auth/oidc/pending",
            Provider,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::NOT_FOUND,
        ),
        row(
            Method::POST,
            "/auth/oidc/register",
            Provider,
            Target::Nothing,
            RequestBody::OidcUsername,
            StatusCode::NOT_FOUND,
        ),
        row(
            Method::GET,
            "/oauth/authorize",
            Public,
            Target::AuthorizationQuery,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/oauth/authorize",
            SignedIn,
            Target::Nothing,
            RequestBody::Authorization,
            StatusCode::OK,
        ),
        // The token endpoints take no cookie: whoever holds the code or token may use it.
        row(
            Method::POST,
            "/oauth/token",
            Public,
            Target::AuthorizationCode,
            RequestBody::TokenExchange,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/oauth/revoke",
            Public,
            Target::Nothing,
            RequestBody::Revocation,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/me",
            SignedIn,
            Target::Me,
            RequestBody::DisplayName,
            StatusCode::OK,
        ),
        row(
            Method::PUT,
            "/me/item-opening",
            SignedIn,
            Target::Nothing,
            RequestBody::ItemOpening,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/jira",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PUT,
            "/teams/{team}/heaps/{heap}/jira",
            jira_owner,
            Target::Heap,
            RequestBody::LinkEpic,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/teams/{team}/heaps/{heap}/jira",
            jira_owner,
            Target::LinkedHeap,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/jira/sync",
            jira_owner,
            Target::LinkedHeap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/waiting",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/agent-heaps",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/agents",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/me/agents/{agent}",
            SignedIn,
            Target::OwnAgent,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/results",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/items",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/items/closed",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/audit",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/search",
            SignedIn,
            Target::Search,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/me/sign-ins",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/me/sign-ins/{id}",
            SignedIn,
            Target::SignIn,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/me/personal-tokens",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/me/personal-tokens",
            SignedIn,
            Target::Nothing,
            RequestBody::NewPersonalToken,
            StatusCode::CREATED,
        ),
        row(
            Method::DELETE,
            "/me/personal-tokens/{id}",
            SignedIn,
            Target::PersonalToken,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/me/team-blocks",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/me/team-blocks/{team}",
            SignedIn,
            Target::TeamBlock,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/me/notifications",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/me/notifications/acknowledge",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/me/notifications/{notification}/acknowledge",
            SignedInOwnRow,
            Target::Notification,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/me/password",
            SignedIn,
            Target::OwnAccount,
            RequestBody::ChangePassword,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/me/email-changes",
            SignedInWithMail,
            Target::OwnAccount,
            RequestBody::EmailChange,
            StatusCode::ACCEPTED,
        ),
        row(
            Method::GET,
            "/me/history",
            SignedIn,
            Target::OwnAccount,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/operator/accounts",
            Operator,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/operator/accounts/{user_id}/sign-ins",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/operator/accounts/{user_id}/deactivate",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/operator/accounts/{user_id}/end-sign-ins",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/operator/accounts/{user_id}/reactivate",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::POST,
            "/operator/accounts/{user_id}/reset-link",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/operator/accounts/{user_id}/free-address",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/operator/accounts/{user_id}/history",
            Operator,
            Target::AnAccount,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/auth/registration",
            Public,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/password-resets",
            Public,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/password-resets",
            Mail,
            Target::Nothing,
            RequestBody::ResetRequest,
            StatusCode::ACCEPTED,
        ),
        row(
            Method::GET,
            "/password-resets/{token}",
            Public,
            Target::ResetLink,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/password-resets/{token}",
            Public,
            Target::ResetLink,
            RequestBody::NewPassword,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/email-changes/{token}",
            Mail,
            Target::ResetLink,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/email-confirmations/{token}",
            Public,
            Target::ConfirmationLink,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/due-choices",
            SignedIn,
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        // Every user is the admin of their personal team, so every signed-in caller here may look users up. The
        // refusal for a user who is no team's admin is tested in `teams.rs`.
        row(
            Method::GET,
            "/users",
            SharedTeam {
                permission: Permission::ManageTeam,
            },
            Target::UserQuery,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams",
            SignedIn,
            Target::Nothing,
            RequestBody::Name,
            StatusCode::CREATED,
        ),
        row(
            Method::GET,
            "/teams/{team}",
            team(ViewTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/audit",
            team(ViewTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/data",
            team(ViewTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}",
            team(ManageTeam),
            Target::Team,
            RequestBody::Name,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/members",
            team(ManageTeam),
            Target::NewUser,
            RequestBody::AddMember,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/members/{username}",
            team(ManageTeam),
            Target::ExtraMember,
            RequestBody::Promote,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/teams/{team}/members/{username}",
            team(ManageTeam),
            Target::ExtraMember,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::POST,
            "/teams/{team}/leave",
            team(LeaveTeam),
            Target::FreshTeam,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::GET,
            "/teams/{team}/invite-links",
            team(ManageTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/invite-links",
            team(ManageTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/invite-links/{id}/revoke",
            team(ManageTeam),
            Target::InviteLink,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/invites/{token}",
            Public,
            Target::ForeignInviteLink,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/invites/{token}/join",
            SignedIn,
            Target::ForeignInviteLink,
            RequestBody::Empty,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/invites/{token}/register",
            Public,
            Target::ForeignInviteLink,
            RequestBody::Registration,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps",
            team(ManageHeaps),
            Target::Nothing,
            RequestBody::Name,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps",
            team(ManageHeaps),
            Target::NoteForHeap,
            RequestBody::HeapFromNote,
            StatusCode::CREATED,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}",
            manage_heap(true),
            Target::HeapVersion,
            RequestBody::Name,
            StatusCode::OK,
        ),
        // The same route again: a context and links need ConfigureHeap, since agent runs read the context as their
        // instructions and get the links with it.
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}",
            configure,
            Target::HeapVersion,
            RequestBody::HeapContext,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}",
            configure,
            Target::HeapVersion,
            RequestBody::HeapLinks,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/weights",
            configure,
            Target::HeapVersion,
            RequestBody::Weights,
            StatusCode::OK,
        ),
        // The caller's own setting, not the heap's data: any role that may view the heap sets it, archived or not.
        row(
            Method::PUT,
            "/teams/{team}/heaps/{heap}/priority",
            view,
            Target::Heap,
            RequestBody::HeapPriority,
            StatusCode::OK,
        ),
        // The caller's own default heap, a setting like the priority: setting it again, or clearing one that isn't the
        // default, succeeds without a change.
        row(
            Method::PUT,
            "/teams/{team}/heaps/{heap}/default",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::DELETE,
            "/teams/{team}/heaps/{heap}/default",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        // The caller's own agent heaps, as for the default heap: adding one already in, or taking out one that isn't,
        // succeeds without a change.
        row(
            Method::PUT,
            "/teams/{team}/heaps/{heap}/agent",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/teams/{team}/heaps/{heap}/agent",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        // A read that carries a body, so it works on an archived heap too.
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/ranking/preview",
            view,
            Target::Heap,
            RequestBody::RankingPreview,
            StatusCode::OK,
        ),
        // Archiving and unarchiving say what the heap should end up as, so they succeed on an archived heap too.
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/archive",
            manage_heap(false),
            Target::FreshHeap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/unarchive",
            manage_heap(false),
            Target::FreshHeap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/closed",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/audit",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items",
            edit,
            Target::Heap,
            RequestBody::NewItem,
            StatusCode::CREATED,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}",
            view,
            Target::OpenItem,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/items/{item}",
            edit,
            Target::OpenItem,
            RequestBody::Rename,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/steps",
            edit,
            Target::TaskWithStep,
            RequestBody::NewStep,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/items/{item}/steps/{step}",
            edit,
            Target::TaskWithStep,
            RequestBody::TickStep,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/questions",
            edit,
            Target::OpenItem,
            RequestBody::NewQuestion,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/comments",
            edit,
            Target::OpenItem,
            RequestBody::NewComment,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/documents",
            edit,
            Target::OpenItem,
            RequestBody::NewDocument,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/versions",
            edit,
            Target::ItemWithDocument,
            RequestBody::NewDocument,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/images",
            edit,
            Target::OpenItem,
            RequestBody::NewImage,
            StatusCode::CREATED,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}/images/{sha}",
            view,
            Target::ItemWithImage,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/versions/{version}/blocks/{key}",
            view,
            Target::ItemWithHtmlBlock,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}/documents",
            view,
            Target::OpenItem,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}",
            view,
            Target::ItemWithDocument,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/diff",
            view,
            Target::ItemWithTwoVersions,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments",
            edit,
            Target::ItemWithDocument,
            RequestBody::NewComment,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments/{comment}/replies",
            edit,
            Target::ItemWithDocumentComment,
            RequestBody::NewComment,
            StatusCode::CREATED,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments",
            view,
            Target::ItemWithDocument,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/items/{item}/questions/{question}",
            edit,
            Target::ItemWithQuestion,
            RequestBody::ReplyToQuestion,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/turn",
            edit,
            Target::OpenItem,
            RequestBody::SendToAgent,
            StatusCode::CREATED,
        ),
        row(
            Method::DELETE,
            "/teams/{team}/heaps/{heap}/items/{item}/turn",
            edit,
            Target::OpenItem,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/turn/retry",
            edit,
            Target::StuckItem,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/turn/redo",
            edit,
            Target::ReachedItem,
            RequestBody::RedoTurn,
            StatusCode::CREATED,
        ),
        // The queue refuses an archived heap even to read, as it is for claiming.
        row(
            Method::GET,
            "/work/next",
            edit,
            Target::Queue,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/work/queue",
            edit,
            Target::Queue,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/runs",
            edit,
            Target::Claimable,
            RequestBody::Claim,
            StatusCode::CREATED,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/heartbeat",
            Access::OwnRun,
            Target::OwnRun,
            RequestBody::Empty,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/new-comments",
            Access::OwnRun,
            Target::OwnRun,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/reached",
            Access::OwnRun,
            Target::OwnRun,
            RequestBody::Reached,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/hand-back",
            Access::OwnRun,
            Target::OwnRun,
            RequestBody::HandBack,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/watch",
            Access::OwnRun,
            Target::OwnRun,
            RequestBody::Watch,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/work/watches",
            edit,
            Target::Queue,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/watches/{turn}/fire",
            edit,
            Target::WatchingTurn,
            RequestBody::FireWatch,
            StatusCode::NO_CONTENT,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/finish",
            Access::OwnRun,
            Target::OwnRun,
            RequestBody::Finish,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/review",
            Access::OwnRun,
            Target::EndedRun,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/work/runs/{run}/review/finish",
            Access::OwnRun,
            Target::ReviewedRun,
            RequestBody::Finish,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/reopen",
            edit,
            Target::ClosedItem,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/became",
            edit,
            Target::NoteWithTaskMade,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/to-step",
            edit,
            Target::NoteAndTask,
            RequestBody::NoteToStep,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/move",
            edit,
            Target::ItemAndSecondHeap,
            RequestBody::MoveItem,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/items/{item}/place",
            edit,
            Target::ItemAndAnchor,
            RequestBody::PlaceItem,
            StatusCode::OK,
        ),
        row(
            Method::DELETE,
            "/teams/{team}/heaps/{heap}/items/{item}/place",
            edit,
            Target::OpenItem,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/items/move",
            team(EditItems),
            Target::ItemsAndSecondHeap,
            RequestBody::MoveItems,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/tags",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/tags",
            edit,
            Target::Heap,
            RequestBody::NewTag,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/tags/{tag_id}",
            edit,
            Target::Tag,
            RequestBody::RenameTag,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/tags",
            team(ViewTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/tags",
            team(EditItems),
            Target::Nothing,
            RequestBody::NewTag,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/tags/{tag_id}",
            team(EditItems),
            Target::TeamTag,
            RequestBody::RenameTag,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/views",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/views",
            edit,
            Target::Heap,
            RequestBody::NewView,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/views/{view_id}",
            edit,
            Target::SavedView,
            RequestBody::Name,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/views/{view_id}/archive",
            edit,
            Target::SavedView,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/views/{view_id}/unarchive",
            edit,
            Target::SavedView,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/heaps/{heap}/parameters",
            view,
            Target::Heap,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters",
            configure,
            Target::Heap,
            RequestBody::NewParameter,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}",
            configure,
            Target::Parameter,
            RequestBody::NewParameter,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/archive",
            configure,
            Target::Parameter,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/options",
            configure,
            Target::Parameter,
            RequestBody::NewOption,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/options",
            configure,
            Target::Parameter,
            RequestBody::ArrangeOptions,
            StatusCode::OK,
        ),
        row(
            Method::PUT,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/tags",
            configure,
            Target::Parameter,
            RequestBody::LinkTags,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/options/{option_id}/archive",
            configure,
            Target::ParameterOption,
            RequestBody::ArchiveOption,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/team",
            configure,
            Target::ParameterToMakeTeam,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/use",
            configure,
            Target::TeamParameter,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/stop-using",
            configure,
            Target::TeamParameter,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/heaps/{heap}/parameters/{parameter_id}/heap-tags",
            configure,
            Target::UsedTeamParameter,
            RequestBody::ChangeHeapTagLinks,
            StatusCode::OK,
        ),
        row(
            Method::GET,
            "/teams/{team}/parameters",
            team(ViewTeam),
            Target::Nothing,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/parameters",
            team(ConfigureHeap),
            Target::Nothing,
            RequestBody::NewParameter,
            StatusCode::CREATED,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/parameters/{parameter_id}",
            team(ConfigureHeap),
            Target::TeamParameter,
            RequestBody::NewParameter,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/parameters/{parameter_id}/archive",
            team(ConfigureHeap),
            Target::TeamParameter,
            RequestBody::Empty,
            StatusCode::OK,
        ),
        row(
            Method::PUT,
            "/teams/{team}/parameters/{parameter_id}/tags",
            team(ConfigureHeap),
            Target::TeamParameter,
            RequestBody::LinkTags,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/parameters/{parameter_id}/options",
            team(ConfigureHeap),
            Target::TeamParameter,
            RequestBody::NewOption,
            StatusCode::OK,
        ),
        row(
            Method::PATCH,
            "/teams/{team}/parameters/{parameter_id}/options",
            team(ConfigureHeap),
            Target::TeamParameter,
            RequestBody::ArrangeOptions,
            StatusCode::OK,
        ),
        row(
            Method::POST,
            "/teams/{team}/options/{option_id}/archive",
            team(ConfigureHeap),
            Target::TeamParameterOption,
            RequestBody::ArchiveOption,
            StatusCode::OK,
        ),
    ]
}

#[derive(Clone, Copy, Debug)]
enum Caller {
    Anonymous,
    Outsider,
    Member,
    Admin,
}

/// What a call should return: a status, plus the problem `code` for errors.
#[derive(Debug, PartialEq)]
struct Outcome {
    status: StatusCode,
    code: Option<String>,
}

impl Outcome {
    fn success(status: StatusCode) -> Self {
        Self { status, code: None }
    }

    fn problem(status: StatusCode, code: &str) -> Self {
        Self {
            status,
            code: Some(code.to_owned()),
        }
    }

    fn of(response: &TestResponse) -> Self {
        let code = if response.status.is_success() {
            None
        } else {
            response.body["code"].as_str().map(str::to_owned)
        };
        Self {
            status: response.status,
            code,
        }
    }
}

fn expected_outcome(endpoint: &Endpoint, caller: Caller, archived: bool) -> Outcome {
    let (permission, writes) = match endpoint.access {
        Access::Public => return Outcome::success(endpoint.success),
        Access::Provider | Access::Mail => return Outcome::problem(StatusCode::NOT_FOUND, "not_found"),
        Access::SignedInWithMail if matches!(caller, Caller::Anonymous) => {
            return Outcome::problem(StatusCode::UNAUTHORIZED, "unauthenticated");
        }
        Access::SignedInWithMail => return Outcome::problem(StatusCode::NOT_FOUND, "not_found"),
        Access::SignedIn
        | Access::SignedInOwnRow
        | Access::Operator
        | Access::Heap { .. }
        | Access::Team { .. }
        | Access::SharedTeam { .. }
        | Access::OwnRun
            if matches!(caller, Caller::Anonymous) =>
        {
            return Outcome::problem(StatusCode::UNAUTHORIZED, "unauthenticated");
        }
        Access::Operator | Access::SignedInOwnRow => return Outcome::problem(StatusCode::NOT_FOUND, "not_found"),
        Access::SignedIn => return Outcome::success(endpoint.success),
        Access::OwnRun => {
            return if matches!(caller, Caller::Outsider) {
                Outcome::problem(StatusCode::NOT_FOUND, "not_found")
            } else {
                Outcome::success(endpoint.success)
            };
        }
        Access::Heap { permission, writes } => (permission, writes),
        Access::Team { permission } => (permission, false),
        Access::SharedTeam { permission } => {
            if matches!(caller, Caller::Outsider) {
                return Outcome::problem(StatusCode::FORBIDDEN, "forbidden");
            }
            (permission, false)
        }
    };
    let role = match caller {
        Caller::Anonymous => return Outcome::problem(StatusCode::UNAUTHORIZED, "unauthenticated"),
        // Non-members can't tell a heap or team they may not see from one that doesn't exist.
        Caller::Outsider => return Outcome::problem(StatusCode::NOT_FOUND, "not_found"),
        Caller::Member => Role::Member,
        Caller::Admin => Role::Admin,
    };
    if !permission.is_granted_to(role) {
        return Outcome::problem(StatusCode::FORBIDDEN, "forbidden");
    }
    if archived && writes {
        return Outcome::problem(StatusCode::CONFLICT, "heap_archived");
    }
    Outcome::success(endpoint.success)
}

struct Account {
    email: String,
    session: String,
}

/// A team with an admin and a member sharing one heap, plus a user from another team.
struct World {
    app: TestApp,
    admin: Account,
    member: Account,
    outsider: Account,
    team: String,
    heap: String,
    /// The shared team's and heap's slugs, for `{team}` and `{heap}`.
    team_slug: String,
    heap_slug: String,
    /// Counter for names that must be unique: emails and tag names.
    unique_names: AtomicU32,
    /// The fake Jira site, and the key of its epic.
    _jira: FakeJira,
    epic_key: String,
}

impl World {
    async fn build() -> Result<Self> {
        // Jira is set up, with the shared team's admin as its owner.
        let jira = FakeJira::start().await?;
        let epic_key = jira.add_epic("Shared work");
        let app = TestApp::start()
            .await?
            .with_tick(None, Some(jira.settings("admin@example.test")?));
        let (admin_session, _) = app.register_as("admin@example.test", "Ada").await?;
        let (member_session, _) = app.register_as("member@example.test", "Ben").await?;
        let (outsider_session, _) = app.register("outsider@example.test").await?;

        // A personal team takes no members, so the shared team is one of its own.
        let created = app
            .send(
                Method::POST,
                "/api/v1/teams",
                Some(&admin_session),
                Some(json!({ "name": "Shared" })),
            )
            .await?;
        let team = created.body["id"].as_str().context("team has no id")?.to_owned();
        let team_slug = created.body["slug"].as_str().context("team has no slug")?.to_owned();
        let created = app
            .send(
                Method::POST,
                &format!("/api/v1/teams/{team_slug}/heaps"),
                Some(&admin_session),
                Some(json!({ "name": "Shared" })),
            )
            .await?;
        let heap = created.body["id"].as_str().context("heap has no id")?.to_owned();
        let heap_slug = created.body["slug"].as_str().context("heap has no slug")?.to_owned();
        let member_id = user_id(&app, &member_session).await?;
        app.add_member(&team, &member_id, Role::Member).await?;

        Ok(Self {
            app,
            admin: Account {
                email: "admin@example.test".to_owned(),
                session: admin_session,
            },
            member: Account {
                email: "member@example.test".to_owned(),
                session: member_session,
            },
            outsider: Account {
                email: "outsider@example.test".to_owned(),
                session: outsider_session,
            },
            team,
            heap,
            team_slug,
            heap_slug,
            unique_names: AtomicU32::new(0),
            _jira: jira,
            epic_key,
        })
    }

    fn account(&self, caller: Caller) -> Option<&Account> {
        match caller {
            Caller::Anonymous => None,
            Caller::Outsider => Some(&self.outsider),
            Caller::Member => Some(&self.member),
            Caller::Admin => Some(&self.admin),
        }
    }

    /// The shared heap's path under `/api/v1`.
    fn heap_path(&self) -> String {
        format!("/api/v1/teams/{}/heaps/{}", self.team_slug, self.heap_slug)
    }

    /// Creates an item as the admin, closing it when `closed`, and returns its key and version.
    async fn create_item(&self, closed: bool) -> Result<(String, String)> {
        self.create_item_from(closed, None).await
    }

    /// As [`Self::create_item`]; with `note_id` the item is a task split from that note.
    async fn create_item_from(&self, closed: bool, note_id: Option<&Value>) -> Result<(String, String)> {
        let mut body = json!({ "need": "expected", "title": "Target" });
        if let Some(note_id) = note_id {
            body["origin"] = json!({ "item_id": note_id, "age": "keep" });
        }
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/items", self.heap_path()),
                Some(&self.admin.session),
                Some(body),
            )
            .await?;
        let key = created.body["key"].as_str().context("item has no key")?.to_owned();
        if !closed {
            return Ok((key, created.body["version"].to_string()));
        }
        let done = self
            .app
            .send_with(
                Method::PATCH,
                &format!("{}/items/{key}", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "state": "done" })),
                &[
                    ("x-csrf-protection", "1"),
                    ("if-match", &created.body["version"].to_string()),
                ],
            )
            .await?;
        Ok((key, done.body["version"].to_string()))
    }

    /// Creates a task with one step as the admin and returns the task's key and the step's version.
    async fn create_task_with_step(&self, note_id: Option<&Value>) -> Result<(String, String)> {
        let (key, version) = self.create_item_from(false, note_id).await?;
        let item_path = format!("{}/items/{key}", self.heap_path());
        let admin = &self.admin.session;
        let task = self
            .app
            .patch(admin, &item_path, &json!(version), json!({ "kind": "task" }))
            .await?;
        anyhow::ensure!(task.status == StatusCode::OK, "make task failed: {}", task.body);
        let added = self
            .app
            .send(
                Method::POST,
                &format!("{item_path}/steps"),
                Some(admin),
                Some(json!({ "title": "Target step" })),
            )
            .await?;
        anyhow::ensure!(added.status == StatusCode::CREATED, "add step failed: {}", added.body);
        Ok((key, added.body["steps"][0]["version"].to_string()))
    }

    /// Creates an open note as the admin, and a task made from it. Returns the note's key.
    async fn create_note_with_task_made(&self) -> Result<String> {
        let (key, _) = self.create_item(false).await?;
        let note = self
            .app
            .send(
                Method::GET,
                &format!("{}/items/{key}", self.heap_path()),
                Some(&self.admin.session),
                None,
            )
            .await?;
        let made = self
            .app
            .send(
                Method::POST,
                &format!("{}/items", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({
                    "title": "Made",
                    "need": "nice_to_have",
                    "kind": "task",
                    "origin": { "item_id": note.body["id"], "age": "keep" },
                })),
            )
            .await?;
        anyhow::ensure!(made.status == StatusCode::CREATED, "split failed: {}", made.body);
        Ok(key)
    }

    /// Creates an item with one open question as the admin and returns the item's key and the question's version.
    async fn create_item_with_question(&self) -> Result<(String, String)> {
        let (key, _) = self.create_item(false).await?;
        let asked = self
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/questions", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "kind": "question", "text": "Which CA?" })),
            )
            .await?;
        anyhow::ensure!(asked.status == StatusCode::CREATED, "ask failed: {}", asked.body);
        Ok((key, asked.body["questions"][0]["version"].to_string()))
    }

    /// Creates an item as the admin and publishes a document on it. Returns its key.
    async fn create_item_with_document(&self) -> Result<String> {
        Ok(self.create_item_with_source("# Plan\n\nDo it.\n").await?.0)
    }

    /// Creates an item as the admin and publishes a document of `source` on it. Returns its key and the key of the
    /// document's first block.
    async fn create_item_with_source(&self, source: &str) -> Result<(String, String)> {
        let (key, _) = self.create_item(false).await?;
        let published = self
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/documents", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "title": "Plan", "source": source })),
            )
            .await?;
        anyhow::ensure!(
            published.status == StatusCode::CREATED,
            "publish failed: {}",
            published.body
        );
        let block = published.body["blocks"][0]["key"].as_str().context("no block")?;
        Ok((key, block.to_owned()))
    }

    /// Creates an item as the admin with a context, and has `sender` (who puts the heap in their agent heaps) send it
    /// to an agent: only its sender's agent takes it. Returns its key.
    async fn create_item_with_turn(&self, sender: &str, need: &str) -> Result<String> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/items", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "need": need, "title": "Target", "description": "Why and how" })),
            )
            .await?;
        let key = created.body["key"].as_str().context("item has no key")?.to_owned();
        let joined = self
            .app
            .send(Method::PUT, &format!("{}/agent", self.heap_path()), Some(sender), None)
            .await?;
        anyhow::ensure!(joined.status == StatusCode::OK, "joining failed: {}", joined.body);
        let sent = self
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/turn", self.heap_path()),
                Some(sender),
                Some(json!({ "reach": "one" })),
            )
            .await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        Ok(key)
    }

    async fn end_run(&self, session: &str, run: &str) -> Result<()> {
        let path = format!("/api/v1/work/runs/{run}/finish");
        let finished = self
            .app
            .send(
                Method::POST,
                &path,
                Some(session),
                Some(json!({ "failure": "crashed" })),
            )
            .await?;
        anyhow::ensure!(finished.status == StatusCode::OK, "finish failed: {}", finished.body);
        Ok(())
    }

    async fn start_review(&self, session: &str, run: &str) -> Result<()> {
        let path = format!("/api/v1/work/runs/{run}/review");
        let started = self.app.send(Method::POST, &path, Some(session), None).await?;
        anyhow::ensure!(started.status == StatusCode::OK, "review failed: {}", started.body);
        Ok(())
    }

    /// Claims as `session` until the run holds `key`; the runs of other items it claims on the way stay live.
    /// Returns the run's ID.
    async fn claim_item(&self, session: &str, key: &str) -> Result<String> {
        let heaps = json!({ "heaps": [format!("{}/{}", self.team_slug, self.heap_slug)] });
        for _ in 0..50 {
            let claimed = self
                .app
                .send(Method::POST, "/api/v1/work/runs", Some(session), Some(heaps.clone()))
                .await?;
            anyhow::ensure!(claimed.status.is_success(), "claim failed: {}", claimed.body);
            let run = &claimed.body["run"];
            anyhow::ensure!(!run.is_null(), "nothing left to claim");
            if run["item"]["key"].as_str() == Some(key) {
                return Ok(run["id"].as_str().context("run has no id")?.to_owned());
            }
        }
        anyhow::bail!("{key} was not claimed")
    }

    /// Creates an item whose turn is stuck: three claims of it as the admin, each finished as failed. Returns its key.
    /// Creates an item with context, sends it to an agent and has a run reach the goal. Returns its key.
    async fn create_reached_item(&self) -> Result<String> {
        let key = self.create_item_with_turn(&self.admin.session, "critical").await?;
        let run = self.claim_item(&self.admin.session, &key).await?;
        let reached = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/work/runs/{run}/reached"),
                Some(&self.admin.session),
                Some(json!({ "result": "Added the context" })),
            )
            .await?;
        anyhow::ensure!(reached.status == StatusCode::OK, "reached failed: {}", reached.body);
        Ok(key)
    }

    /// Creates an item with context, sends it to an agent and has a run end by watching a pull request. Returns the
    /// turn's ID.
    async fn create_watching_turn(&self, sender: &str) -> Result<String> {
        let key = self.create_item_with_turn(sender, "critical").await?;
        let run = self.claim_item(sender, &key).await?;
        let watched = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/work/runs/{run}/watch"),
                Some(sender),
                Some(json!({ "url": "https://example.test/acme/app/pull/1" })),
            )
            .await?;
        anyhow::ensure!(watched.status == StatusCode::OK, "watch failed: {}", watched.body);
        let watches = self
            .app
            .send(
                Method::GET,
                &format!("/api/v1/work/watches?heaps={}/{}", self.team_slug, self.heap_slug),
                Some(sender),
                None,
            )
            .await?;
        let found = watches.body["watches"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|watch| watch["key"].as_str() == Some(key.as_str()))
            .context("the watch isn't listed")?;
        Ok(found["turn_id"].as_str().context("no turn id")?.to_owned())
    }

    async fn create_stuck_item(&self, sender: &str) -> Result<String> {
        let key = self.create_item_with_turn(sender, "critical").await?;
        for _ in 0..3 {
            let run = self.claim_item(sender, &key).await?;
            let finished = self
                .app
                .send(
                    Method::POST,
                    &format!("/api/v1/work/runs/{run}/finish"),
                    Some(sender),
                    Some(json!({ "failure": "crashed" })),
                )
                .await?;
            anyhow::ensure!(finished.status == StatusCode::OK, "finish failed: {}", finished.body);
        }
        Ok(key)
    }

    /// Creates a tag as the admin and returns its ID and version.
    async fn create_tag(&self) -> Result<(String, String)> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/tags", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "name": self.unique_name("target") })),
            )
            .await?;
        let id = created.body["id"].as_str().context("tag has no id")?.to_owned();
        Ok((id, created.body["version"].to_string()))
    }

    /// Creates a tag of the shared team as the admin and returns its ID and version.
    async fn create_team_tag(&self) -> Result<(String, String)> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/teams/{}/tags", self.team_slug),
                Some(&self.admin.session),
                Some(json!({ "name": self.unique_name("team-target") })),
            )
            .await?;
        let id = created.body["id"].as_str().context("team tag has no id")?.to_owned();
        Ok((id, created.body["version"].to_string()))
    }

    /// Saves a view of the shared heap as the admin and returns its ID and version.
    async fn create_saved_view(&self) -> Result<(String, String)> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/views", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "name": "Target" })),
            )
            .await?;
        let id = created.body["id"].as_str().context("view has no id")?.to_owned();
        Ok((id, created.body["version"].to_string()))
    }

    /// Creates a parameter with two options as the admin and returns its body.
    async fn create_parameter(&self) -> Result<Value> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/parameters", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "name": self.unique_name("target"), "options": ["High", "Low"] })),
            )
            .await?;
        anyhow::ensure!(
            created.status == StatusCode::CREATED,
            "create parameter failed: {}",
            created.body
        );
        Ok(created.body)
    }

    /// Creates a parameter of the shared team with two options as the admin and returns its body.
    async fn create_team_parameter(&self) -> Result<Value> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/teams/{}/parameters", self.team_slug),
                Some(&self.admin.session),
                Some(json!({ "name": self.unique_name("team-target"), "options": ["High", "Low"] })),
            )
            .await?;
        anyhow::ensure!(
            created.status == StatusCode::CREATED,
            "create team parameter failed: {}",
            created.body
        );
        Ok(created.body)
    }

    /// Registers a new user and returns their session and ID.
    async fn new_user(&self) -> Result<(String, String)> {
        let email = format!("{}@example.test", self.unique_name("user"));
        let (session, _) = self.app.register(&email).await?;
        let id = user_id(&self.app, &session).await?;
        Ok((session, id))
    }

    /// Adds a new user to the shared team as a member and returns their username.
    async fn new_member(&self) -> Result<String> {
        let (session, id) = self.new_user().await?;
        self.app.add_member(&self.team, &id, Role::Member).await?;
        let me = self.app.send(Method::GET, "/api/v1/me", Some(&session), None).await?;
        Ok(me.body["user"]["username"]
            .as_str()
            .context("user has no username")?
            .to_owned())
    }

    /// A new team whose admins are a new user and the shared team's admin, with the shared team's member in it.
    /// Returns its slug.
    async fn new_team(&self) -> Result<String> {
        let (owner, _) = self.new_user().await?;
        let created = self
            .app
            .send(
                Method::POST,
                "/api/v1/teams",
                Some(&owner),
                Some(json!({ "name": "Fresh" })),
            )
            .await?;
        let team = created.body["id"].as_str().context("team has no id")?.to_owned();
        let admin_id = user_id(&self.app, &self.admin.session).await?;
        let member_id = user_id(&self.app, &self.member.session).await?;
        self.app.add_member(&team, &admin_id, Role::Admin).await?;
        self.app.add_member(&team, &member_id, Role::Member).await?;
        Ok(created.body["slug"].as_str().context("team has no slug")?.to_owned())
    }

    /// The token of a working invite link of a new team, made by its new admin.
    async fn new_invite_token(&self) -> Result<String> {
        let (owner, _) = self.new_user().await?;
        let created = self
            .app
            .send(
                Method::POST,
                "/api/v1/teams",
                Some(&owner),
                Some(json!({ "name": "Foreign" })),
            )
            .await?;
        let slug = created.body["slug"].as_str().context("team has no slug")?;
        let made = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/teams/{slug}/invite-links"),
                Some(&owner),
                None,
            )
            .await?;
        Ok(made.body["token"].as_str().context("link has no token")?.to_owned())
    }

    /// The token of a working reset link of a new account.
    async fn new_reset_token(&self) -> Result<String> {
        let email = format!("{}@example.test", self.unique_name("user"));
        self.app.register(&email).await?;
        self.app.make_reset_link(&common::username_for(&email)).await
    }

    /// The token of a working confirmation link of a new account. This server has no mail, so the account is made on
    /// a copy of it that has, and the token is read from the mail.
    async fn new_confirmation_token(&self) -> Result<String> {
        let dir = tempfile::tempdir()?;
        let mailed = self.app.with_mail(dir.path())?;
        let email = format!("{}@example.test", self.unique_name("user"));
        let body = json!({
            "email": email,
            "username": common::username_for(&email),
            "display_name": "Tester",
            "password": PASSWORD,
        });
        let made = mailed
            .send(Method::POST, "/api/v1/auth/register", None, Some(body))
            .await?;
        anyhow::ensure!(made.status == StatusCode::ACCEPTED, "register failed: {}", made.body);
        let mail = common::wait_for_mails(dir.path(), 1).await?.remove(0);
        let (_, after) = mail.split_once("/confirm/").context("no link in the mail")?;
        Ok(after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect())
    }

    /// A new heap in the shared team, created by its admin. Returns its slug.
    async fn new_heap(&self) -> Result<String> {
        let created = self.create_heap().await?;
        Ok(created["slug"].as_str().context("heap has no slug")?.to_owned())
    }

    /// Makes a heap in the shared team as the admin and returns its body.
    async fn create_heap(&self) -> Result<Value> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/teams/{}/heaps", self.team_slug),
                Some(&self.admin.session),
                Some(json!({ "name": "Fresh" })),
            )
            .await?;
        anyhow::ensure!(
            created.status == StatusCode::CREATED,
            "create heap failed: {}",
            created.body
        );
        Ok(created.body)
    }

    async fn create_note(&self) -> Result<(String, Value)> {
        let (key, _) = self.create_item(false).await?;
        let found = self
            .app
            .send(
                Method::GET,
                &format!("{}/items/{key}", self.heap_path()),
                Some(&self.admin.session),
                None,
            )
            .await?;
        Ok((key, found.body))
    }

    async fn create_task(&self) -> Result<Value> {
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/items", self.heap_path()),
                Some(&self.admin.session),
                Some(json!({ "need": "expected", "title": "A task", "kind": "task" })),
            )
            .await?;
        anyhow::ensure!(
            created.status == StatusCode::CREATED,
            "create task failed: {}",
            created.body
        );
        Ok(created.body)
    }

    fn unique_name(&self, prefix: &str) -> String {
        format!("{prefix}{}", self.unique_names.fetch_add(1, Ordering::Relaxed))
    }

    async fn sign_in(&self, account: &Account) -> Result<String> {
        let response = self
            .app
            .send(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(json!({ "email": account.email, "password": PASSWORD })),
            )
            .await?;
        response.session_cookie.context("sign-in set no cookie")
    }

    /// The body for `body`. `user` is the user [`Target::NewUser`] made, and `parameter` the parameter
    /// [`Target::Parameter`] or [`Target::ParameterOption`] made.
    fn body(&self, body: RequestBody, user: Option<&str>, parameter: &Value) -> Option<Value> {
        match body {
            RequestBody::Empty => None,
            RequestBody::Registration => {
                let username = self.unique_name("new");
                let email = format!("{username}@example.test");
                Some(json!({ "email": email, "username": username, "display_name": "New", "password": PASSWORD }))
            }
            RequestBody::SignIn => Some(json!({ "email": self.admin.email, "password": PASSWORD })),
            RequestBody::ConfirmationAddress => Some(json!({
                "login": self.admin.email,
                "password": PASSWORD,
                "email": "right@example.test",
            })),
            RequestBody::NewPersonalToken => Some(json!({ "name": "ci" })),
            RequestBody::OidcUsername => Some(json!({ "username": self.unique_name("oidc") })),
            RequestBody::NewItem => Some(json!({ "title": "New", "need": "expected" })),
            RequestBody::Rename => Some(json!({ "title": "Renamed" })),
            RequestBody::NoteToStep => Some(json!({ "task_id": parameter["id"] })),
            RequestBody::HeapFromNote => Some(json!({
                "name": self.unique_name("name"),
                "context": "A project.",
                "origin_id": parameter["id"],
            })),
            RequestBody::MoveItem => Some(json!({ "heap_id": parameter["id"] })),
            RequestBody::PlaceItem => Some(json!({ "anchor": parameter["id"], "side": "above" })),
            RequestBody::MoveItems => Some(parameter.clone()),
            RequestBody::NewStep => Some(json!({ "title": "A step" })),
            RequestBody::TickStep => Some(json!({ "state": "ticked" })),
            RequestBody::NewQuestion => Some(json!({ "kind": "question", "text": "Which CA?" })),
            RequestBody::ReplyToQuestion => Some(json!({ "reply": { "comment": "Internal" } })),
            RequestBody::NewComment => Some(json!({ "body": "Use the internal CA." })),
            RequestBody::NewImage => None,
            RequestBody::NewDocument => Some(json!({ "title": "Plan", "source": "# Plan\n\nDo it.\n" })),
            RequestBody::SendToAgent => Some(json!({ "reach": "one" })),
            RequestBody::RedoTurn => Some(json!({ "line": "Use the new CA." })),
            RequestBody::Claim => Some(json!({ "heaps": [format!("{}/{}", self.team_slug, self.heap_slug)] })),
            RequestBody::Reached => {
                Some(json!({ "result": "Added the context", "links": ["https://example.test/pr/1"] }))
            }
            RequestBody::HandBack => Some(json!({ "reason": "Nothing to do" })),
            RequestBody::Watch => Some(json!({ "url": "https://example.test/acme/app/pull/1" })),
            RequestBody::FireWatch => Some(json!({ "what": "- Merged." })),
            RequestBody::Finish => Some(json!({})),
            RequestBody::NewTag => Some(json!({ "name": self.unique_name("new") })),
            RequestBody::RenameTag => Some(json!({ "name": self.unique_name("renamed") })),
            RequestBody::NewView => Some(json!({ "name": "Blocked", "view": { "blocked": "shown" } })),
            RequestBody::Name => Some(json!({ "name": self.unique_name("name") })),
            RequestBody::HeapContext => Some(json!({ "context": "Where the work is reviewed" })),
            RequestBody::HeapLinks => Some(json!({ "links": [{ "name": "Repo", "url": "https://example.com" }] })),
            RequestBody::Weights => Some(json!({ "need": 11 })),
            RequestBody::LinkEpic => Some(json!({ "epic_key": self.epic_key })),
            RequestBody::HeapPriority => Some(json!({ "priority": 3 })),
            RequestBody::RankingPreview => Some(json!({})),
            RequestBody::AddMember => Some(json!({ "user_id": user })),
            RequestBody::Promote => Some(json!({ "role": "admin" })),
            RequestBody::ItemOpening => Some(json!({ "item_opening": "full_screen" })),
            RequestBody::DisplayName => Some(json!({ "display_name": self.unique_name("Name") })),
            RequestBody::NewParameter => Some(json!({ "name": self.unique_name("parameter") })),
            RequestBody::NewOption => Some(json!({ "label": "Middle" })),
            RequestBody::ArrangeOptions => {
                let mut options = parameter["options"].as_array().cloned().unwrap_or_default();
                options.reverse();
                Some(json!({ "options": options }))
            }
            RequestBody::ArchiveOption => Some(json!({ "replacement_option_id": parameter["options"][1]["id"] })),
            RequestBody::LinkTags => Some(json!({ "tag_ids": [] })),
            RequestBody::ChangeHeapTagLinks => Some(json!({ "link": [], "unlink": [] })),
            RequestBody::NewPassword => Some(json!({ "password": PASSWORD })),
            RequestBody::ResetRequest => Some(json!({ "email": "ada@example.test" })),
            RequestBody::EmailChange => Some(json!({ "email": "new@example.test", "current_password": PASSWORD })),
            RequestBody::ChangePassword => Some(json!({ "current_password": PASSWORD, "password": PASSWORD })),
            RequestBody::Authorization => Some(common::cli_authorization()),
            // Sent as forms by `call`.
            RequestBody::TokenExchange | RequestBody::Revocation => None,
        }
    }

    /// The session that sends the item an endpoint works on: the one `held` names, else the caller's own so the hold
    /// doesn't refuse them, or the admin's when they can't send (an outsider or no one).
    fn sender<'a>(&'a self, session: Option<&'a str>, caller: Caller, held: Option<Caller>) -> &'a str {
        if let Some(account) = held.and_then(|holder| self.account(holder)) {
            return &account.session;
        }
        match session {
            Some(session) if !matches!(caller, Caller::Outsider) => session,
            _ => &self.admin.session,
        }
    }

    /// Prepares what `endpoint` needs, then calls it as `caller`, with the heap archived for the call when asked.
    async fn call(&self, endpoint: &Endpoint, caller: Caller, archived: bool) -> Result<TestResponse> {
        self.call_with(endpoint, caller, archived, None, false).await
    }

    /// As [`Self::call`], and when `held` names a caller, the target item is first made theirs: they send it to their
    /// agent, so they hold it and the others are teammates. A target that is no open item is left alone.
    ///
    /// With `split_from_note`, an open item or a task with a step is made as a task split from a fresh note, and
    /// `held` sends that note instead of the target.
    async fn call_with(
        &self,
        endpoint: &Endpoint,
        caller: Caller,
        archived: bool,
        held: Option<Caller>,
        split_from_note: bool,
    ) -> Result<TestResponse> {
        // A send is refused in a heap outside the sender's agent heaps, and an earlier call may have taken it out.
        for session in [&self.admin.session, &self.member.session] {
            self.app.accept_heap(session, &self.heap).await?;
        }
        let account = self.account(caller);
        let mut session = account.map(|a| a.session.clone());
        let mut path = endpoint
            .path
            .replace("{heap}", &self.heap_slug)
            .replace("{team}", &self.team_slug);
        let mut if_match = None;
        let mut new_user = None;
        let mut parameter = Value::Null;
        let mut code = None;
        // The key of the open item the request writes to, to hold it when asked.
        let mut target_key: Option<String> = None;
        let mut note_id = None;
        let mut note_key = None;
        if split_from_note && matches!(endpoint.target, Target::OpenItem | Target::TaskWithStep) {
            let (key, _) = self.create_item(false).await?;
            let note = self
                .app
                .send(
                    Method::GET,
                    &format!("{}/items/{key}", self.heap_path()),
                    Some(&self.admin.session),
                    None,
                )
                .await?;
            note_id = Some(note.body["id"].clone());
            note_key = Some(key);
        }
        match endpoint.target {
            Target::Nothing | Target::Heap => {}
            Target::LinkedHeap => {
                let linked = self
                    .app
                    .send(
                        Method::PUT,
                        &format!("{}/jira", self.heap_path()),
                        Some(&self.admin.session),
                        Some(json!({ "epic_key": self.epic_key })),
                    )
                    .await?;
                anyhow::ensure!(linked.status == StatusCode::OK, "link failed: {}", linked.body);
            }
            Target::Search => path.push_str("?q=rotate"),
            Target::HeapVersion => {
                let heap = self
                    .app
                    .send(Method::GET, &self.heap_path(), Some(&self.admin.session), None)
                    .await?;
                if_match = Some(heap.body["version"].to_string());
            }
            Target::FreshHeap => {
                path = endpoint
                    .path
                    .replace("{heap}", &self.new_heap().await?)
                    .replace("{team}", &self.team_slug);
            }
            Target::Team => {
                let team = self
                    .app
                    .send(
                        Method::GET,
                        &format!("/api/v1/teams/{}", self.team_slug),
                        Some(&self.admin.session),
                        None,
                    )
                    .await?;
                if_match = Some(team.body["version"].to_string());
            }
            Target::ExtraMember => path = path.replace("{username}", &self.new_member().await?),
            Target::NewUser => new_user = Some(self.new_user().await?.1),
            Target::FreshTeam => path = endpoint.path.replace("{team}", &self.new_team().await?),
            Target::InviteLink => {
                let made = self
                    .app
                    .send(
                        Method::POST,
                        &format!("/api/v1/teams/{}/invite-links", self.team_slug),
                        Some(&self.admin.session),
                        None,
                    )
                    .await?;
                let id = made.body["id"].as_str().context("invite link has no id")?;
                path = path.replace("{id}", id);
            }
            Target::ForeignInviteLink => path = path.replace("{token}", &self.new_invite_token().await?),
            Target::ResetLink => path = path.replace("{token}", &self.new_reset_token().await?),
            Target::ConfirmationLink => path = path.replace("{token}", &self.new_confirmation_token().await?),
            Target::Me => {
                if let Some(session) = &session {
                    let me = self.app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
                    if_match = Some(me.body["user"]["version"].to_string());
                }
            }
            Target::SignIn => {
                // Anonymous callers get a sign-in's shape and no sign-in, and are refused before it matters.
                let mut id = "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40".to_owned();
                if let Some(session) = &session {
                    self.app.sign_in_cli(session).await?;
                    let listed = self
                        .app
                        .send(Method::GET, "/api/v1/me/sign-ins", Some(session), None)
                        .await?;
                    id = listed.body["sign_ins"][0]["id"]
                        .as_str()
                        .context("no sign-in listed")?
                        .to_owned();
                }
                path = path.replace("{id}", &id);
            }
            Target::PersonalToken => {
                // Anonymous callers get a token's shape and no token, and are refused before it matters.
                let mut id = "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40".to_owned();
                if let Some(session) = &session {
                    let made = self.app.make_personal_token(session, "ci", None).await?;
                    id = made.body["token"]["id"]
                        .as_str()
                        .context("no personal token made")?
                        .to_owned();
                }
                path = path.replace("{id}", &id);
            }
            Target::TeamBlock => {
                path = endpoint.path.replace("{team}", "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f41");
            }
            Target::Notification => {
                path = endpoint
                    .path
                    .replace("{notification}", "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f42");
            }
            Target::UserQuery => path.push_str("?query=example"),
            Target::AuthorizationQuery => path.push_str(&format!(
                "?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state=s",
                common::CLI_CLIENT,
                "http%3A%2F%2F127.0.0.1%3A53682%2Fcallback",
                common::PKCE_CHALLENGE,
            )),
            Target::AuthorizationCode => code = Some(self.app.approve_cli(&self.admin.session).await?),
            Target::Queue => path.push_str(&format!("?heaps={}/{}", self.team_slug, self.heap_slug)),
            Target::Claimable => {
                // Only a member can take work, so an outsider's or anonymous call finds the admin's send.
                let sender = match session.as_deref() {
                    Some(session) if !matches!(caller, Caller::Outsider) => session,
                    _ => &self.admin.session,
                };
                self.create_item_with_turn(sender, "critical").await?;
            }
            // Held by their sender: the caller's own, or the admin's when the caller can't send.
            Target::StuckItem => {
                let sender = self.sender(session.as_deref(), caller, held);
                path = path.replace("{item}", &self.create_stuck_item(sender).await?);
            }
            Target::WatchingTurn => {
                let sender = self.sender(session.as_deref(), caller, held);
                path = path.replace("{turn}", &self.create_watching_turn(sender).await?);
            }
            Target::ReachedItem => path = path.replace("{item}", &self.create_reached_item().await?),
            Target::OwnAgent => {
                if let Some(session) = session.as_deref() {
                    let claimed = self
                        .app
                        .send(
                            Method::POST,
                            "/api/v1/work/runs",
                            Some(session),
                            Some(json!({ "agent": "laptop" })),
                        )
                        .await?;
                    anyhow::ensure!(claimed.status.is_success(), "claim failed: {}", claimed.body);
                }
                path = path.replace("{agent}", "laptop");
            }
            Target::OwnRun | Target::EndedRun | Target::ReviewedRun => {
                let run = match session.as_deref() {
                    // Only a member of the team can claim in its heap.
                    Some(_) if matches!(caller, Caller::Outsider) => "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40".to_owned(),
                    Some(session) => {
                        let key = self.create_item_with_turn(session, "critical").await?;
                        let run = self.claim_item(session, &key).await?;
                        if !matches!(endpoint.target, Target::OwnRun) {
                            self.end_run(session, &run).await?;
                        }
                        if matches!(endpoint.target, Target::ReviewedRun) {
                            self.start_review(session, &run).await?;
                        }
                        run
                    }
                    None => "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40".to_owned(),
                };
                path = path.replace("{run}", &run);
            }
            Target::OpenItem | Target::ClosedItem => {
                let closed = matches!(endpoint.target, Target::ClosedItem);
                let (key, version) = self.create_item_from(closed, note_id.as_ref()).await?;
                path = path.replace("{item}", &key);
                if_match = Some(version);
                if matches!(endpoint.target, Target::OpenItem) {
                    target_key = Some(key);
                }
            }
            Target::ItemAndSecondHeap => {
                let (key, version) = self.create_item(false).await?;
                path = path.replace("{item}", &key);
                target_key = Some(key);
                if_match = Some(version);
                // The body reads the heap's ID from here, as it reads a parameter's.
                parameter = self.create_heap().await?;
            }
            Target::ItemAndAnchor => {
                let (key, version) = self.create_item(false).await?;
                path = path.replace("{item}", &key);
                target_key = Some(key);
                if_match = Some(version);
                // The body reads the anchor's ID from here.
                parameter = self.create_task().await?;
            }
            Target::ItemsAndSecondHeap => {
                let (key, _) = self.create_item(false).await?;
                target_key = Some(key.clone());
                let item = self
                    .app
                    .send(
                        Method::GET,
                        &format!("{}/items/{key}", self.heap_path()),
                        Some(&self.admin.session),
                        None,
                    )
                    .await?;
                let heap = self.create_heap().await?;
                // The body reads both from here.
                parameter = json!({ "heap_id": heap["id"], "items": [{ "id": item.body["id"], "version": item.body["version"] }] });
            }
            Target::TaskWithStep => {
                let (key, version) = self.create_task_with_step(note_id.as_ref()).await?;
                path = path.replace("{item}", &key).replace("{step}", "1");
                target_key = Some(key);
                if_match = Some(version);
            }
            Target::NoteAndTask => {
                let (key, _) = self.create_item(false).await?;
                path = path.replace("{item}", &key);
                target_key = Some(key);
                // The body reads the task's ID from here.
                parameter = self.create_task().await?;
            }
            Target::NoteForHeap => {
                let (key, note) = self.create_note().await?;
                target_key = Some(key);
                // The body reads the note's ID from here.
                parameter = note;
            }
            Target::NoteWithTaskMade => {
                let key = self.create_note_with_task_made().await?;
                path = path.replace("{item}", &key);
                target_key = Some(key);
            }
            Target::ItemWithDocument => {
                let key = self.create_item_with_document().await?;
                path = path.replace("{item}", &key).replace("{document}", "1");
                target_key = Some(key);
            }
            Target::ItemWithTwoVersions => {
                let key = self.create_item_with_document().await?;
                let published = self
                    .app
                    .send(
                        Method::POST,
                        &format!("{}/items/{key}/documents/1/versions", self.heap_path()),
                        Some(&self.admin.session),
                        Some(json!({ "title": "Plan", "source": "# Plan\n\nDo it today.\n" })),
                    )
                    .await?;
                anyhow::ensure!(
                    published.status == StatusCode::CREATED,
                    "publish failed: {}",
                    published.body
                );
                path = path.replace("{item}", &key).replace("{document}", "1");
                target_key = Some(key);
            }
            Target::ItemWithHtmlBlock => {
                let (key, block) = self.create_item_with_source("```html\n<b>Mockup</b>\n```\n").await?;
                path = path
                    .replace("{item}", &key)
                    .replace("{document}", "1")
                    .replace("{version}", "1")
                    .replace("{key}", &block);
                target_key = Some(key);
            }
            Target::ItemWithImage => {
                let (key, _) = self.create_item(false).await?;
                let uploaded = self
                    .app
                    .send_bytes(
                        Method::POST,
                        &format!("{}/items/{key}/images", self.heap_path()),
                        Some(&self.admin.session),
                        PNG.to_vec(),
                        &[common::CSRF],
                    )
                    .await?;
                anyhow::ensure!(
                    uploaded.status == StatusCode::CREATED,
                    "upload failed: {}",
                    uploaded.body
                );
                let sha = uploaded.body["address"]
                    .as_str()
                    .and_then(|address| address.strip_prefix("image:"))
                    .context("no address")?;
                path = path.replace("{item}", &key).replace("{sha}", sha);
            }
            Target::ItemWithDocumentComment => {
                let key = self.create_item_with_document().await?;
                let commented = self
                    .app
                    .send(
                        Method::POST,
                        &format!("{}/items/{key}/documents/1/comments", self.heap_path()),
                        Some(&self.admin.session),
                        Some(json!({ "body": "A first comment." })),
                    )
                    .await?;
                anyhow::ensure!(
                    commented.status == StatusCode::CREATED,
                    "comment failed: {}",
                    commented.body
                );
                path = path
                    .replace("{item}", &key)
                    .replace("{document}", "1")
                    .replace("{comment}", "1");
                target_key = Some(key);
            }
            Target::ItemWithQuestion => {
                let (key, version) = self.create_item_with_question().await?;
                path = path.replace("{item}", &key).replace("{question}", "1");
                target_key = Some(key);
                if_match = Some(version);
            }
            Target::Tag => {
                let (id, version) = self.create_tag().await?;
                path = path.replace("{tag_id}", &id);
                if_match = Some(version);
            }
            Target::TeamTag => {
                let (id, version) = self.create_team_tag().await?;
                path = path.replace("{tag_id}", &id);
                if_match = Some(version);
            }
            Target::SavedView => {
                let (id, version) = self.create_saved_view().await?;
                path = path.replace("{view_id}", &id);
                if_match = Some(version);
            }
            Target::Parameter => {
                parameter = self.create_parameter().await?;
                let id = parameter["id"].as_str().context("parameter has no id")?;
                path = path.replace("{parameter_id}", id);
                if_match = Some(parameter["version"].to_string());
            }
            Target::ParameterToMakeTeam => {
                parameter = self.create_parameter().await?;
                let id = parameter["id"].as_str().context("parameter has no id")?;
                path = path.replace("{parameter_id}", id);
                // The first answer, to the admin, names what confirms it and changes nothing.
                let refused = self
                    .app
                    .send_with(
                        Method::POST,
                        &format!("/api/v1{path}"),
                        Some(&self.admin.session),
                        None,
                        &[common::CSRF],
                    )
                    .await?;
                let token = refused.body["parameter_merge_reach"]["token"]
                    .as_str()
                    .context("no reach to confirm")?;
                path = format!("{path}?confirm_reach={token}");
            }
            Target::TeamParameter => {
                parameter = self.create_team_parameter().await?;
                let id = parameter["id"].as_str().context("team parameter has no id")?;
                path = path.replace("{parameter_id}", id);
                if_match = Some(parameter["version"].to_string());
            }
            Target::UsedTeamParameter => {
                parameter = self.create_team_parameter().await?;
                let id = parameter["id"].as_str().context("team parameter has no id")?;
                path = path.replace("{parameter_id}", id);
                let used = self
                    .app
                    .send(
                        Method::POST,
                        &format!("{}/parameters/{id}/use", self.heap_path()),
                        Some(&self.admin.session),
                        None,
                    )
                    .await?;
                anyhow::ensure!(
                    used.status == StatusCode::OK,
                    "use team parameter failed: {}",
                    used.body
                );
            }
            Target::TeamParameterOption => {
                parameter = self.create_team_parameter().await?;
                let id = parameter["options"][0]["id"]
                    .as_str()
                    .context("team parameter has no option")?;
                path = path.replace("{option_id}", id);
            }
            Target::ParameterOption => {
                parameter = self.create_parameter().await?;
                let id = parameter["options"][0]["id"]
                    .as_str()
                    .context("parameter has no option")?;
                path = path.replace("{option_id}", id);
            }
            Target::OwnAccount => {
                session = match account {
                    Some(_) => Some(self.new_user().await?.0),
                    None => None,
                };
            }
            Target::AnAccount => {
                path = path.replace("{user_id}", "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40");
            }
            Target::FreshSession => {
                session = match account {
                    Some(account) => Some(self.sign_in(account).await?),
                    None => None,
                };
            }
        }
        let held_key = note_key.or(target_key);
        if let (Some(holder), Some(key)) = (held.and_then(|holder| self.account(holder)), &held_key) {
            let sent = self
                .app
                .send(
                    Method::POST,
                    &format!("{}/items/{key}/turn", self.heap_path()),
                    Some(&holder.session),
                    Some(json!({ "reach": "one" })),
                )
                .await?;
            anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        }
        let mut headers = vec![("x-csrf-protection", "1")];
        if let Some(version) = &if_match {
            headers.push(("if-match", version));
        }
        // An HTML block is served only to a frame.
        if matches!(endpoint.target, Target::ItemWithHtmlBlock) {
            headers.push(("sec-fetch-dest", "iframe"));
        }

        match endpoint.body {
            RequestBody::TokenExchange => return self.app.exchange_code(code.as_deref().unwrap_or_default()).await,
            RequestBody::Revocation => {
                return self
                    .app
                    .post_form("/api/v1/oauth/revoke", &[("token", "unknown")])
                    .await;
            }
            _ => {}
        }
        if archived {
            self.app.set_heap_archived(&self.heap, true).await?;
        }
        let response = if matches!(endpoint.body, RequestBody::NewImage) {
            self.app
                .send_bytes(
                    endpoint.method.clone(),
                    &format!("/api/v1{path}"),
                    session.as_deref(),
                    PNG.to_vec(),
                    &headers,
                )
                .await
        } else {
            self.app
                .send_with(
                    endpoint.method.clone(),
                    &format!("/api/v1{path}"),
                    session.as_deref(),
                    self.body(endpoint.body, new_user.as_deref(), &parameter),
                    &headers,
                )
                .await
        };
        if archived {
            self.app.set_heap_archived(&self.heap, false).await?;
        }
        response
    }
}

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("user has no id")?.to_owned())
}

#[gtest]
#[tokio::test]
async fn every_endpoint_answers_each_caller_as_the_roles_table_says() -> Result<()> {
    // Arrange
    let world = World::build().await?;
    let callers = [Caller::Anonymous, Caller::Outsider, Caller::Member, Caller::Admin];
    let mut mismatches = Vec::new();

    // Act
    for endpoint in endpoints() {
        for caller in callers {
            let response = world.call(&endpoint, caller, false).await?;
            let (got, want) = (Outcome::of(&response), expected_outcome(&endpoint, caller, false));
            if got != want {
                mismatches.push(format!(
                    "{} {} as {caller:?}: got {got:?}, want {want:?}",
                    endpoint.method, endpoint.path
                ));
            }
        }
    }

    // Assert
    expect_that!(mismatches, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn archived_heaps_refuse_writes_and_allow_reads() -> Result<()> {
    // Arrange
    let world = World::build().await?;
    let heap_endpoints = endpoints()
        .into_iter()
        .filter(|e| matches!(e.access, Access::Heap { .. }));
    let mut mismatches = Vec::new();

    // Act
    for endpoint in heap_endpoints {
        for caller in [Caller::Member, Caller::Admin] {
            let response = world.call(&endpoint, caller, true).await?;
            let (got, want) = (Outcome::of(&response), expected_outcome(&endpoint, caller, true));
            if got != want {
                mismatches.push(format!(
                    "{} {} as {caller:?}: got {got:?}, want {want:?}",
                    endpoint.method, endpoint.path
                ));
            }
        }
    }

    // Assert
    expect_that!(mismatches, is_empty());
    Ok(())
}

/// What the teammate of the item's holder gets from `endpoint`, whose target an admin's agent holds.
enum Teammate {
    /// The write is refused with `item_held`.
    Refused,
    /// The row's own success: a read, or a write the hold leaves open.
    Open,
}

#[gtest]
#[tokio::test]
async fn held_items_refuse_writes_by_everyone_but_the_holder() -> Result<()> {
    // Arrange: the rows that work on one item, a note for a heap or a watch of one. Redo is left out: it is refused
    // unless no turn is open, so its item is never held.
    let world = World::build().await?;
    let on_item = |endpoint: &Endpoint| {
        (endpoint.path.contains("{item}") || endpoint.path == "/work/watches/{turn}/fire")
            && !endpoint.path.ends_with("/turn/redo")
    };
    let rows: Vec<Endpoint> = endpoints()
        .into_iter()
        .filter(|endpoint| {
            on_item(endpoint) || matches!(endpoint.target, Target::NoteForHeap | Target::ItemsAndSecondHeap)
        })
        .collect();
    let mut mismatches = Vec::new();

    // Act
    for endpoint in &rows {
        let teammate = if matches!(endpoint.method, Method::GET)
            || endpoint.path.ends_with("/place")
            || (endpoint.method == Method::DELETE && endpoint.path.ends_with("/turn"))
            // A closed item has no open turn.
            || matches!(endpoint.target, Target::ClosedItem)
        {
            Teammate::Open
        } else {
            Teammate::Refused
        };
        // Making a heap is for admins, so there the teammate is the admin and the member holds the note.
        let (holder, teammate_caller, held_name) = if matches!(endpoint.target, Target::NoteForHeap) {
            (Caller::Member, Caller::Admin, "Ben")
        } else {
            (Caller::Admin, Caller::Member, "Ada")
        };
        let name = format!("{} {}", endpoint.method, endpoint.path);
        let refused = world
            .call_with(endpoint, teammate_caller, false, Some(holder), false)
            .await?;
        match teammate {
            Teammate::Refused => {
                let bulk = matches!(endpoint.target, Target::ItemsAndSecondHeap);
                let problem = if bulk {
                    &refused.body["not_moved"][0]["problem"]
                } else {
                    &refused.body
                };
                let ok = refused.status == if bulk { StatusCode::OK } else { StatusCode::CONFLICT }
                    && problem["code"] == "item_held"
                    && problem["title"].as_str().is_some_and(|title| title.contains(held_name))
                    && problem["item_key"].is_string();
                if !ok {
                    mismatches.push(format!(
                        "{name} as the teammate: got {} {}",
                        refused.status, refused.body
                    ));
                }
            }
            Teammate::Open => {
                if Outcome::of(&refused) != Outcome::success(endpoint.success) {
                    mismatches.push(format!(
                        "{name} as the teammate: got {} {}",
                        refused.status, refused.body
                    ));
                }
            }
        }
        // The holder, on a fresh item, does what the row does, and a send finds the turn open.
        let own = world
            .call_with(endpoint, Caller::Admin, false, Some(Caller::Admin), false)
            .await?;
        let wanted = if endpoint.path.ends_with("/items/{item}/turn") && endpoint.method == Method::POST {
            Outcome::problem(StatusCode::CONFLICT, "turn_open")
        } else {
            Outcome::success(endpoint.success)
        };
        if Outcome::of(&own) != wanted {
            mismatches.push(format!("{name} as the holder: got {} {}", own.status, own.body));
        }
    }

    // Assert
    expect_that!(mismatches, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn items_split_from_a_held_note_refuse_writes_by_everyone_but_the_holder() -> Result<()> {
    // Arrange: the rows that write to one open item, made as a task split from a note the admin sends.
    let world = World::build().await?;
    let rows: Vec<Endpoint> = endpoints()
        .into_iter()
        .filter(|endpoint| {
            matches!(endpoint.target, Target::OpenItem | Target::TaskWithStep)
                && endpoint.method != Method::GET
                && !endpoint.path.ends_with("/place")
                && !(endpoint.method == Method::DELETE && endpoint.path.ends_with("/turn"))
                // Redo is refused unless no turn is open, so its item is never held.
                && !endpoint.path.ends_with("/turn/redo")
        })
        .collect();
    let mut mismatches = Vec::new();

    // Act
    for endpoint in &rows {
        let refused = world
            .call_with(endpoint, Caller::Member, false, Some(Caller::Admin), true)
            .await?;

        // Assert
        let ok = refused.status == StatusCode::CONFLICT
            && refused.body["code"] == "item_held"
            && refused.body["title"]
                .as_str()
                .is_some_and(|title| title.contains("Ada"))
            && refused.body["item_key"].is_string();
        if !ok {
            mismatches.push(format!(
                "{} {} as the teammate: got {} {}",
                endpoint.method, endpoint.path, refused.status, refused.body
            ));
        }
    }
    expect_that!(rows.is_empty(), eq(false));
    expect_that!(mismatches, is_empty());
    Ok(())
}

#[gtest]
#[test]
fn every_endpoint_is_in_the_table() -> Result<()> {
    // Arrange
    let spec = serde_json::to_value(api::openapi())?;
    let paths = spec["paths"].as_object().context("spec has no paths")?;
    let documented: BTreeSet<String> = paths
        .iter()
        .flat_map(|(path, item)| {
            let methods = item
                .as_object()
                .map(|m| m.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            methods
                .into_iter()
                .map(move |method| format!("{} {path}", method.to_uppercase()))
        })
        .filter(|route| !route.starts_with("PARAMETERS "))
        .collect();

    // Act
    let tabled: BTreeSet<String> = endpoints()
        .iter()
        .map(|e| format!("{} /api/v1{}", e.method, e.path))
        .collect();

    // Assert
    expect_that!(
        documented.difference(&tabled).collect::<Vec<_>>(),
        is_empty(),
        "endpoints missing from the table"
    );
    expect_that!(
        tabled.difference(&documented).collect::<Vec<_>>(),
        is_empty(),
        "table rows with no endpoint"
    );
    Ok(())
}

/// The OpenAPI document offers the bearer scheme on an operation exactly when its handler takes a token: every
/// operation that lists the session scheme is called with a working personal token and nothing else, and answers
/// `401 unauthenticated` if and only if the document leaves the bearer scheme off. Path parameters are a made-up ID
/// and bodies are empty, so most calls fail later, on what they name; only the `401` counts.
#[gtest]
#[tokio::test]
async fn the_bearer_scheme_is_offered_exactly_where_a_token_is_taken() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    let made = app.make_personal_token(&session, "ci", None).await?;
    let token = made.body["secret"].as_str().context("no secret")?.to_owned();
    let spec = serde_json::to_value(api::openapi())?;
    let paths = spec["paths"].as_object().context("spec has no paths")?;
    let made_up = "7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40";
    let mut mismatches = Vec::new();

    // Act
    for (path, item) in paths {
        let url = path
            .split('/')
            .map(|segment| if segment.starts_with('{') { made_up } else { segment })
            .collect::<Vec<_>>()
            .join("/");
        for (method, operation) in item.as_object().into_iter().flatten() {
            let schemes: BTreeSet<&str> = operation["security"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|requirement| requirement.as_object())
                .flat_map(|requirement| requirement.keys().map(String::as_str))
                .collect();
            if !schemes.contains("session") {
                continue;
            }
            let method = Method::from_bytes(method.to_uppercase().as_bytes())?;
            let body = matches!(method, Method::POST | Method::PUT | Method::PATCH).then(|| json!({}));
            let response = app.send_bearer(method.clone(), &url, &token, body).await?;
            let refused = Outcome::of(&response) == Outcome::problem(StatusCode::UNAUTHORIZED, "unauthenticated");
            let offered = schemes.contains("bearer");
            if refused == offered {
                let says = if offered { "offers" } else { "leaves off" };
                mismatches.push(format!(
                    "{method} {path}: the document {says} the bearer scheme, but a token got {}",
                    response.status
                ));
            }
        }
    }

    // Assert
    expect_that!(mismatches, is_empty());
    Ok(())
}
