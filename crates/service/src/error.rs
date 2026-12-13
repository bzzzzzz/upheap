use domain::comment::CommentError;
use domain::email_change::EmailChangeLinkError;
use domain::handle::{Handle, ItemKey};
use domain::heap::{Heap, HeapParentError, MAX_TEAM_HEAPS};
use domain::invite_link::InviteLinkError;
use domain::item::ItemError;
use domain::item::MAX_HEAP_OPEN_ITEMS;
use domain::oauth::{AuthorizationError, GrantError, RevokeReason};
use domain::parameter::ParameterError;
use domain::password_reset::ResetLinkError;
use domain::permission::Permission;
use domain::question::QuestionError;
use domain::ranking::PlaceError;
use domain::run::{NotReached, RunError};
use domain::step::StepError;
use domain::team::TeamError;
use domain::turn::TurnError;
use domain::user::User;
use domain::validation::Field;
use domain::{
    Duration, HeapId, ItemId, OptionId, ParameterId, SavedViewId, TagId, Timestamp, UserId, ValidationError, Version,
};
use store::StoreError;

use crate::oidc::OidcRefusal;
use crate::parameters::ParameterMergeReach;
use crate::tags::MergeReach;

/// Why a use case failed. `api` maps each variant to an HTTP status and a stable code.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("invalid input")]
    Invalid(#[from] ValidationError),
    /// The resource doesn't exist, or the caller isn't a member of the team that owns it.
    #[error("not found")]
    NotFound,
    #[error("missing permission {0:?}")]
    Forbidden(Permission),
    #[error("not signed in")]
    Unauthenticated,
    /// A personal token or an OAuth access token that was revoked, and why when that was recorded.
    #[error("the token was revoked")]
    TokenRevoked { reason: Option<RevokeReason> },
    /// A personal token whose time passed.
    #[error("the token has expired")]
    TokenExpired,
    /// The identity provider turned the person's access off over SCIM, so no sign-in opens a session for them.
    #[error("the account is deactivated")]
    AccountDeactivated,
    /// An operator turned the account off, so no sign-in opens a session for the person. A code of its own beside
    /// [`ServiceError::AccountDeactivated`], so the web app can say who turned it off.
    #[error("the account is turned off")]
    AccountTurnedOff,
    /// The ID token a sign-on proxy forwarded isn't good: bad signature, issuer, audience, time or subject claim.
    #[error("the sign-on proxy's ID token is not valid")]
    ProxyAuthInvalid,
    /// The sign-on proxy's issuer can't be reached for the keys that tell a token good or bad.
    #[error("the sign-on proxy's issuer is unavailable; try again shortly")]
    ProxyIssuerUnavailable,
    /// A good ID token from the sign-on proxy whose subject has no account yet: the person picks a username.
    #[error("no account for this sign-on yet")]
    ProxyAccountNeeded,
    /// The sign-on proxy's token can't make a new account, for the reason given.
    #[error("the sign-on can't make an account: {}", .0.code())]
    ProxySignInRefused(OidcRefusal),
    /// An operator action on an account whose state the sign-in provider owns, or a password for such an account,
    /// which has none in Upheap.
    #[error("the account is managed by the sign-in provider")]
    AccountProviderManaged,
    /// An operator freeing the address of an account whose address is confirmed: whoever confirmed it owns it.
    #[error("the address is confirmed, so it can't be freed")]
    AddressConfirmed,
    /// An operator turning off their own account, which would lock them out.
    #[error("an operator can't turn off their own account")]
    OwnAccount,
    #[error("email or password is wrong")]
    InvalidCredentials,
    /// The right password for an account that hasn't confirmed its address, on a server with mail set up. A new link
    /// was mailed.
    #[error("Confirm your address first: we mailed you a new link.")]
    EmailNotConfirmed,
    /// The current password given to change the password is not the user's.
    #[error("the current password is wrong")]
    WrongPassword,
    /// The email address used up its sign-in attempts for now.
    #[error("too many sign-in attempts; try again in {}", in_minutes(*retry_after))]
    TooManySignInAttempts { retry_after: Duration },
    /// The email address used up its password reset requests for now.
    #[error("too many reset requests for this address; try again in {}", in_minutes(*retry_after))]
    TooManyResetRequests { retry_after: Duration },
    /// The account used up its address changes for now, which each mail a link.
    #[error("too many address changes for this account; try again in {}", in_minutes(*retry_after))]
    TooManyAddressChanges { retry_after: Duration },
    /// Too many password hashes or diffs are running; try again.
    #[error("the server is busy; try again shortly")]
    Busy { retry_after: Duration },
    #[error("an account with this email already exists")]
    EmailTaken,
    /// Another user or team has the username or team slug, or another heap of the team has the heap slug. `hint` is
    /// a free one to offer instead, when the use case looked for one.
    #[error("this {field} is taken")]
    HandleTaken { field: Field, hint: Option<Handle> },
    /// An OAuth authorization request that can't be approved, found before anything was stored.
    #[error(transparent)]
    Authorization(#[from] AuthorizationError),
    /// A token request whose code or refresh token can't be exchanged.
    #[error(transparent)]
    InvalidGrant(#[from] GrantError),
    #[error("registration is disabled on this server")]
    RegistrationClosed,
    /// A password path, on a server whose only way in is the provider named `label`.
    #[error("This server signs in through {label}.")]
    PasswordSignInOff { label: String },
    #[error("heap {heap_id} is archived")]
    HeapArchived { heap_id: HeapId },
    /// A send, or a request for changes, in a heap the sender's agent doesn't take work from.
    #[error("your agent doesn't take work from heap {heap_id}")]
    HeapNotAgents { heap_id: HeapId },
    /// A write to an item whose open turn another person opened: it is theirs until the turn ends.
    #[error("{}'s agent has this item", .holder.display_name.as_str())]
    ItemHeld { key: ItemKey, holder: Box<User> },
    /// A send, or a request for changes, with a `changed_at` older than someone else's change to the item. The message
    /// is the newest such change, and how many more there were; `changed_at` is the item's newest entry now.
    #[error("{title}")]
    ItemChanged { title: String, changed_at: Timestamp },
    /// The heap asked to be a parent can't be one.
    #[error(transparent)]
    HeapParent(#[from] HeapParentError),
    /// Publishing a document on an item that has the most documents it may.
    #[error("an item can have at most {} documents", domain::document::MAX_DOCUMENTS)]
    TooManyDocuments,
    /// Publishing a version of a document that has the most versions it may.
    #[error("a document can have at most {} versions", domain::document::MAX_VERSIONS)]
    TooManyVersions,
    /// Uploading a new image to an item that stores the most images it may.
    #[error("an item can hold at most {max} images")]
    TooManyItemImages { max: u32 },
    /// Uploading a new image that would take an item's images past the most bytes they may take together.
    #[error("an item's images can take at most {max_bytes} bytes together")]
    ItemImagesTooLarge { max_bytes: u64 },
    /// Making a personal token for a user who has the most live ones they may.
    #[error("you have {max} live personal tokens, the most you can have; revoke one first")]
    TooManyPersonalTokens { max: u64 },
    /// Naming a new agent (or bringing a removed one back) for a user who has the most live agents they may.
    #[error("you have {max} agents, the most you can have; remove one first")]
    TooManyAgents { max: usize },
    /// Making a personal token that never expires for a provider account, whose tokens must expire.
    #[error("A provider account's token must expire: pick 30 days, 90 days or 1 year.")]
    TokenExpiryNotOffered,
    /// Making a heap in a team that has the most heaps it may.
    #[error("a team may have at most {} heaps", MAX_TEAM_HEAPS)]
    TooManyHeaps,
    /// Adding, reopening or moving an item into a heap that has the most non-closed items it may.
    #[error(
        "a heap may hold at most {} items that aren't closed; close some first",
        MAX_HEAP_OPEN_ITEMS
    )]
    HeapFull,
    /// Archiving a heap without the request saying its active descendants go with it; `heaps` are those, in the
    /// order of the walk below the heap.
    #[error("This heap has heaps under it; archive them with it or move them first")]
    HeapHasDescendants { heaps: Vec<Heap> },
    /// Renaming or archiving a team's root heap, which follows the team.
    #[error(
        "The team's root heap follows the team: it can't be renamed or archived on its own; rename the team instead"
    )]
    RootHeapFixed,
    /// Unarchiving a heap whose parent is still archived.
    #[error("The heap this one is under is archived; unarchive that one first")]
    HeapParentArchived,
    #[error("this changed since you loaded it (version {} expected, {} current)", expected.get(), current.get())]
    VersionConflict { expected: Version, current: Version },
    #[error(transparent)]
    Item(#[from] ItemError),
    /// An item can't be placed where it was asked to.
    #[error(transparent)]
    Place(#[from] PlaceError),
    #[error(transparent)]
    Step(#[from] StepError),
    #[error(transparent)]
    Question(#[from] QuestionError),
    #[error(transparent)]
    Comment(#[from] CommentError),
    #[error(transparent)]
    Turn(#[from] TurnError),
    /// A run that can't take the write, or a write a run is refused.
    #[error(transparent)]
    Run(#[from] RunError),
    /// A watch fired after its turn ended or its watch was cleared.
    #[error("This watch is over.")]
    WatchOver,
    /// `work reached` on an item that is not at the turn's goal.
    #[error(transparent)]
    NotReached(#[from] NotReached),
    /// A tag ID in the request doesn't name a tag of the item's heap.
    #[error("tag {tag_id} is not a tag of this heap")]
    TagNotInHeap { tag_id: TagId },
    /// A tag ID in the request doesn't name a tag in use of the request's team.
    #[error("tag {tag_id} is not a tag of this team")]
    TagNotInTeam { tag_id: TagId },
    /// The blocker in the request isn't an item of the blocked item's heap.
    #[error("item {item_id} is not an item of this heap")]
    BlockerNotInHeap { item_id: ItemId },
    /// The item to make a new one from isn't an item of the heap the new one is made in.
    #[error("item {item_id} is not an item of this heap")]
    OriginNotInHeap { item_id: ItemId },
    /// The task a note is made a step of isn't a task of the note's heap, or isn't there for the caller.
    #[error("item {item_id} is not an item of this heap")]
    StepTaskNotInHeap { item_id: ItemId },
    /// Only a note is split.
    #[error("item {item_id} is not a note, so nothing is made from it")]
    OriginNotANote { item_id: ItemId },
    /// Nothing is made from an item that is done, won't do or became.
    #[error("item {item_id} is closed, so nothing can be made from it")]
    OriginClosed { item_id: ItemId },
    /// A note can become other items only once something was made from it.
    #[error("nothing was made from item {item_id}")]
    NothingMade { item_id: ItemId },
    #[error("item {item_id} is closed, so nothing can wait for it")]
    BlockerClosed { item_id: ItemId },
    /// The blocker already waits, directly or through others, for the item being blocked.
    #[error("item {item_id} already waits for this item, so it can't block it")]
    BlockingCycle { item_id: ItemId },
    /// The heap an item is moved to doesn't exist, or is in a team the caller isn't in. One error for both, so a
    /// stranger learns nothing about other teams' heaps.
    #[error("there is no heap {heap_id} to move the item to")]
    MoveTargetNotFound { heap_id: HeapId },
    /// A note that open heaps were made from can't leave its team, since a run's `became` defines the tasks in those
    /// heaps.
    #[error("item {item_id} has heaps made from it, so it can't move to another team")]
    NoteHasHeaps { item_id: ItemId },
    #[error(transparent)]
    Team(#[from] TeamError),
    /// An invite link that can't be used to join its team.
    #[error(transparent)]
    InviteLink(#[from] InviteLinkError),
    /// A password reset link that can't be used to set a password.
    #[error(transparent)]
    ResetLink(#[from] ResetLinkError),
    /// An email change link that can't be used to change an address.
    #[error(transparent)]
    EmailChangeLink(#[from] EmailChangeLinkError),
    /// An email confirmation link that can't be used to confirm an address. It fails like an email change link.
    #[error(transparent)]
    ConfirmationLink(EmailChangeLinkError),
    /// The user to add to a team doesn't exist.
    #[error("there is no user {user_id}")]
    UserNotFound { user_id: UserId },
    /// The user to add to a team hasn't confirmed their address.
    #[error("user {user_id} hasn't confirmed their address")]
    UserUnconfirmed { user_id: UserId },
    /// The user to add to a team can't be added to it. The message doesn't say why.
    #[error("user {user_id} can't be added to the team")]
    UserNotAddable { user_id: UserId },
    /// An archived saved view can't be changed.
    #[error("saved view {view_id} is archived")]
    SavedViewArchived { view_id: SavedViewId },
    #[error("a tag called {name:?} already exists here")]
    TagNameTaken { name: String },
    /// The name is a team tag of the heap's team; `name` is the team tag's, as stored.
    #[error("{name:?} is a team tag; use it instead")]
    TeamTagNameTaken { name: String },
    /// A team tag write that would merge heap tags was not confirmed with the token of their current reach.
    #[error(
        "{name:?} merges {} into the team tag",
        heap_tags(reach.entries.len())
    )]
    TagMergeUnconfirmed { name: String, reach: MergeReach },
    /// Making a heap parameter a team parameter was not confirmed with the token of its current reach.
    #[error("{}", unconfirmed_message(reach.entries.len() - 1))]
    ParameterMergeUnconfirmed { reach: ParameterMergeReach },
    #[error(transparent)]
    Parameter(#[from] ParameterError),
    #[error("this heap already has a parameter called {name:?}")]
    ParameterNameTaken { name: String },
    /// A parameter is archived only when no open item has a value for it.
    #[error("{items} open items still have a value for parameter {parameter_id}; clear them first")]
    ParameterInUse { parameter_id: ParameterId, items: usize },
    /// A list filter names an option that isn't an option of the heap's parameters.
    #[error("option {option_id} is not an option of this heap's parameters")]
    OptionNotInHeap { option_id: OptionId },
    /// A list filter across heaps names an option that isn't an option of the request's team's parameters.
    #[error("option {option_id} is not an option of this team's parameters")]
    OptionNotInTeam { option_id: OptionId },
    /// The random source failed, so no item key could be made.
    #[error("random source failed: {0}")]
    RandomSource(String),
    #[error("password hashing failed: {0}")]
    PasswordHashing(String),
    #[error("a blocking task failed: {0}")]
    BlockingTask(String),
    /// The epic to link a heap to isn't there for the server's Jira account.
    #[error("Jira has no issue {key}, or the account can't see it")]
    JiraEpicNotFound { key: String },
    /// The issue to link a heap to isn't an epic.
    #[error("{key} is a {issue_type}, not an epic")]
    JiraNotAnEpic { key: String, issue_type: String },
    /// Jira can't be asked, or refused. The message is Jira's error with its causes, never the token.
    #[error("{message}")]
    JiraUnavailable { message: String },
    /// The heap has no Jira epic linked, for an unlink or a sync.
    #[error("The heap isn't linked to a Jira epic")]
    JiraNotLinked,
    /// A sync asked for while the Jira job's lease is held.
    #[error("A sync is running already; try again in a minute")]
    JiraSyncRunning,
    #[error("storage failed")]
    Store(#[from] StoreError),
}

/// A duplicate-key failure on a write that sets a handle means another row has it.
pub(crate) fn handle_taken_on_duplicate(err: StoreError, field: Field) -> ServiceError {
    match err {
        StoreError::Duplicate(_) => ServiceError::HandleTaken { field, hint: None },
        other => ServiceError::Store(other),
    }
}

/// "1 minute", "12 minutes": a wait in whole minutes, rounded up.
fn in_minutes(wait: Duration) -> String {
    match wait.as_minutes_ceil() {
        1 => "1 minute".to_owned(),
        minutes => format!("{minutes} minutes"),
    }
}

/// What making a parameter a team parameter does, given how many same-named heap parameters merge into it.
fn unconfirmed_message(merged: usize) -> String {
    match merged {
        0 => "making this a team parameter can't be undone: confirm it".to_owned(),
        1 => "making this a team parameter merges 1 same-named heap parameter into it".to_owned(),
        n => format!("making this a team parameter merges {n} same-named heap parameters into it"),
    }
}

/// "1 heap tag", "3 heap tags".
fn heap_tags(count: usize) -> String {
    match count {
        1 => "1 heap tag".to_owned(),
        n => format!("{n} heap tags"),
    }
}
