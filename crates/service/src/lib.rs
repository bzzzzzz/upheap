//! Use cases for Upheap.
//!
//! Every use case takes the caller's [`Principal`], checks the permission it needs before anything else, runs
//! in one transaction, and records its audit entry in that same transaction.

mod access;
pub mod account_history;
pub mod across_heaps;
pub mod agent_heaps;
pub mod agents;
mod audit;
pub mod audit_log;
pub mod auth;
mod clock;
pub mod comments;
mod diff_budget;
pub mod document_comments;
pub mod documents;
pub mod email_change;
pub mod email_confirmation;
mod error;
mod figures;
pub mod group_teams;
pub mod handles;
pub mod heaps;
pub mod items;
pub mod jira;
mod jira_poll;
mod jira_push;
pub mod me;
pub mod moves;
pub mod notifications;
pub mod oauth;
pub mod oidc;
pub mod operators;
pub mod parameters;
pub mod password_reset;
mod personal;
pub mod personal_tokens;
mod placing;
pub mod proxy_auth;
pub mod questions;
mod random;
pub mod saved_views;
pub mod scim;
pub mod search;
mod splitting;
pub mod steps;
pub mod tags;
pub mod teams;
pub mod tick;
pub mod turns;
pub mod users;
pub mod waiting;
pub mod work;

use std::sync::{Arc, Mutex};

use across_heaps::MAX_HEAPS_PER_REQUEST;
use domain::audit::AuditSource;
use domain::item::MAX_HEAP_OPEN_ITEMS;
use domain::sign_in::SignInLimit;
use domain::{Duration, RunId, Timestamp, UserId};
use store::DatabaseConnection;
use uuid::Uuid;

pub use clock::{Clock, ManualClock, SystemClock};
pub use error::ServiceError;
pub use random::{RandomSource, ScriptedRandom, SystemRandom};
pub use store::StoreError;

/// The authenticated caller of a use case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Principal {
    pub user_id: UserId,
    /// The run the request is made in, when an agent makes it (the `Upheap-Run` header). Only the API sets it; a
    /// write made in a run is held to what a run may do (architecture.md, Data model, Runs).
    pub run: Option<RunId>,
    /// The run whose review the request is made in (the `Upheap-Review` header). Only the API sets it; the run stays
    /// `None`, so nothing that reads `run` changes meaning (architecture.md, Data model, Runs).
    pub review: Option<RunId>,
    /// Where the change came from when the Jira sync makes it for the owner; recorded on the audit entries it writes.
    /// Only the sync sets it.
    pub source: Option<AuditSource>,
}

/// Deployment settings the use cases depend on. All of them are about accounts.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Whether anyone can create a local account.
    pub allow_registration: bool,
    /// Whether local accounts may sign in with a password. Off makes the provider the only way in.
    pub password_sign_in: bool,
    /// How long a web session lasts after sign-in.
    pub session_ttl: Duration,
    /// How many sign-in attempts an email address gets.
    pub sign_in_limit: SignInLimit,
    /// The OpenID Connect provider people may sign in through, if the operator set one.
    pub oidc: Option<oidc::OidcSettings>,
    /// The sign-on proxy whose header signs people in, if the operator set one. Excludes [`Settings::oidc`].
    pub proxy_auth: Option<proxy_auth::ProxyAuth>,
    /// The teams whose members come from the provider's groups. Empty when none is mapped.
    pub group_teams: group_teams::GroupTeams,
    /// The provider's SCIM access, if the operator set a token. Needs [`Settings::oidc`] or [`Settings::proxy_auth`].
    pub scim: Option<scim::ScimSettings>,
    /// The scheduler's access to the tick, if the operator set a token.
    pub tick: Option<tick::TickSettings>,
    /// The Jira account the server checks, if the operator set one.
    pub jira: Option<jira::JiraSettings>,
    /// Who to ask, shown where the web app or a mail says to ask whoever runs the server.
    pub operator_contact: Option<String>,
    /// `BASE_URL`, without a trailing slash: the address links the server shows start with, such as the reset link
    /// an operator makes.
    pub base_url: String,
    /// The limits on a document's images.
    pub documents: DocumentLimits,
    /// The most password hashes run at once. Memory is about this times 19 MiB.
    pub password_hash_limit: std::num::NonZeroUsize,
}

/// What a document's images may be, set by the operator.
#[derive(Clone, Copy, Debug)]
pub struct DocumentLimits {
    /// The most bytes an uploaded image may have.
    pub image_max_bytes: u64,
    /// The most distinct images one version of a document may reference.
    pub max_images: u32,
    /// The most images one item may store, whether a version names them or not.
    pub item_max_images: u32,
    /// The most bytes the images of one item may take together.
    pub item_images_max_bytes: u64,
}

impl Default for DocumentLimits {
    /// 5 MiB an image, 20 images a version, 100 images and 100 MiB an item.
    fn default() -> Self {
        Self {
            image_max_bytes: 5 * 1024 * 1024,
            max_images: 20,
            item_max_images: 100,
            item_images_max_bytes: 100 * 1024 * 1024,
        }
    }
}

impl Default for Settings {
    /// Registration closed, 30-day sessions, the default sign-in limit, no provider or proxy, no group-managed team, no SCIM, no tick, no Jira,
    /// `http://localhost:8080` as the base URL, and as many password hashes at once as the process has CPUs.
    fn default() -> Self {
        Self {
            allow_registration: false,
            password_sign_in: true,
            session_ttl: Duration::from_days(30),
            sign_in_limit: SignInLimit::DEFAULT,
            oidc: None,
            proxy_auth: None,
            group_teams: group_teams::GroupTeams::default(),
            scim: None,
            tick: None,
            jira: None,
            operator_contact: None,
            base_url: "http://localhost:8080".to_owned(),
            documents: DocumentLimits::default(),
            password_hash_limit: std::thread::available_parallelism().unwrap_or(std::num::NonZeroUsize::MIN),
        }
    }
}

/// The mail the server sends: the mailer, and the address links in mail start with.
#[derive(Debug)]
struct MailSettings {
    mailer: Arc<mail::Mailer>,
    /// `BASE_URL`, without a trailing slash.
    base_url: String,
}

impl MailSettings {
    /// The server's host as mail names it: `BASE_URL` without its scheme.
    fn host(&self) -> &str {
        self.base_url
            .split_once("://")
            .map_or(self.base_url.as_str(), |(_, rest)| rest)
    }
}

/// Entry point to every use case. Cheap to clone.
#[derive(Clone)]
pub struct Services {
    db: DatabaseConnection,
    clock: Arc<dyn Clock>,
    /// Randomness for item keys.
    random: Arc<dyn RandomSource>,
    /// The most non-closed items a heap may hold.
    max_open_items: usize,
    /// The most heaps one request ranks.
    max_heaps_per_request: usize,
    settings: Arc<Settings>,
    /// Where mail goes, when the server has mail set up.
    mail: Option<Arc<MailSettings>>,
    /// Counts IDs made in the same millisecond, so they still sort in the order they were made.
    id_context: Arc<Mutex<uuid::ContextV7>>,
    /// Bounds the password hashes running at once.
    hash_permits: Arc<tokio::sync::Semaphore>,
    /// Bounds the document diffs running at once. A diff can take its whole budget, so half the cores leave the rest
    /// serving.
    diff_permits: Arc<tokio::sync::Semaphore>,
}

impl Services {
    pub fn new(db: DatabaseConnection, clock: Arc<dyn Clock>, settings: Settings) -> Self {
        let hash_permits = auth::hash_permits(settings.password_hash_limit);
        let diff_permits = Arc::new(tokio::sync::Semaphore::new(
            (std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get) / 2).max(1),
        ));
        Self {
            db,
            clock,
            random: Arc::new(SystemRandom),
            max_open_items: MAX_HEAP_OPEN_ITEMS,
            max_heaps_per_request: MAX_HEAPS_PER_REQUEST,
            settings: Arc::new(settings),
            mail: None,
            id_context: Arc::new(Mutex::new(uuid::ContextV7::new())),
            hash_permits,
            diff_permits,
        }
    }

    /// Draws item keys from `random` in place of the system's random source.
    #[must_use]
    pub fn with_random(mut self, random: Arc<dyn RandomSource>) -> Self {
        self.random = random;
        self
    }

    /// Caps a heap at `n` non-closed items in place of [`MAX_HEAP_OPEN_ITEMS`], so the cap can be tested without
    /// making that many items.
    #[must_use]
    pub fn with_max_open_items(mut self, n: usize) -> Self {
        self.max_open_items = n;
        self
    }

    /// Caps the heaps one request ranks at `n` in place of [`MAX_HEAPS_PER_REQUEST`], so the cap can be tested without
    /// making that many heaps.
    #[must_use]
    pub fn with_max_heaps_per_request(mut self, n: usize) -> Self {
        self.max_heaps_per_request = n;
        self
    }

    /// Sends mail through `mailer`, with links in it starting with `base_url`. Without it mail is off.
    #[must_use]
    pub fn with_mail(mut self, mailer: Arc<mail::Mailer>, base_url: String) -> Self {
        self.mail = Some(Arc::new(MailSettings { mailer, base_url }));
        self
    }

    /// Whether this server has mail set up: it mails password reset links, email change links and email confirmation links.
    pub fn has_mail(&self) -> bool {
        self.mail.is_some()
    }

    /// Sends `mail` in a task of its own, so the answer never waits for the provider. A failure is logged once, with
    /// the user it was for and never the mail, which holds a link. `kind` names the mail in the log. A failed send
    /// isn't retried and a send in flight isn't drained at shutdown: the person asks again.
    pub(crate) fn send_later(&self, settings: &MailSettings, mail: mail::Mail, user_id: UserId, kind: &'static str) {
        let mailer = Arc::clone(&settings.mailer);
        tokio::spawn(async move {
            match mailer.send(mail).await {
                Ok(()) => tracing::info!(%user_id, kind, "mail sent"),
                Err(error) => tracing::warn!(%user_id, kind, ?error, "can't send mail"),
            }
        });
    }

    /// Whether anyone may register (`ALLOW_REGISTRATION`).
    pub fn registration_open(&self) -> bool {
        self.settings.allow_registration
    }

    /// The current time from the injected clock.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// Whether local accounts may sign in with a password.
    pub fn password_sign_in(&self) -> bool {
        self.settings.password_sign_in
    }

    /// Who to ask, as the operator wrote it, if they set one.
    pub fn operator_contact(&self) -> Option<&str> {
        self.settings.operator_contact.as_deref()
    }

    /// The limits on a document's images.
    pub fn document_limits(&self) -> DocumentLimits {
        self.settings.documents
    }

    /// The address links the server shows start with: `BASE_URL`, without a trailing slash.
    pub fn base_url(&self) -> &str {
        &self.settings.base_url
    }

    /// The issuer accounts are keyed by: the OpenID Connect provider's, else the sign-on proxy's. The configuration
    /// allows only one of them.
    pub fn identity_issuer(&self) -> Option<&str> {
        match (&self.settings.oidc, &self.settings.proxy_auth) {
            (Some(oidc), _) => Some(oidc.issuer()),
            (None, proxy) => proxy.as_ref().map(proxy_auth::ProxyAuth::issuer),
        }
    }

    /// Whether the user has an identity at the configured issuer, which makes theirs a provider account: the provider
    /// owns its state, and it has no password in Upheap. No account is one when no provider is configured.
    pub(crate) async fn is_provider_account(&self, user_id: UserId) -> Result<bool, ServiceError> {
        self.is_provider_account_in(&self.db, user_id).await
    }

    /// [`Services::is_provider_account`], read through `db`: a transaction's own connection, for one.
    pub(crate) async fn is_provider_account_in(
        &self,
        db: &impl store::ConnectionTrait,
        user_id: UserId,
    ) -> Result<bool, ServiceError> {
        let Some(issuer) = self.identity_issuer() else {
            return Ok(false);
        };
        Ok(store::identities::find_identity_subject(db, issuer, user_id)
            .await?
            .is_some())
    }

    /// Fails with [`ServiceError::AccountProviderManaged`] for a provider account ([`Services::is_provider_account`]).
    pub(crate) async fn refuse_provider_account(&self, user_id: UserId) -> Result<(), ServiceError> {
        if self.is_provider_account(user_id).await? {
            return Err(ServiceError::AccountProviderManaged);
        }
        Ok(())
    }

    /// Fails with [`ServiceError::AccountProviderManaged`] for a provider account while SCIM is set up, when the
    /// provider's pushes own whether the person is on.
    pub(crate) async fn refuse_scim_managed_account(&self, user_id: UserId) -> Result<(), ServiceError> {
        if self.settings.scim.is_some() && self.is_provider_account(user_id).await? {
            return Err(ServiceError::AccountProviderManaged);
        }
        Ok(())
    }

    /// Refuses with [`ServiceError::PasswordSignInOff`] when the provider is the only way in.
    pub(crate) fn ensure_password_sign_in(&self) -> Result<(), ServiceError> {
        if self.settings.password_sign_in {
            return Ok(());
        }
        let label = self
            .settings
            .oidc
            .as_ref()
            .map(|oidc| oidc.label().to_owned())
            .unwrap_or_else(|| "single sign-on".to_owned());
        Err(ServiceError::PasswordSignInOff { label })
    }

    /// Fails with [`ServiceError::Unauthenticated`] for a local user (not a [provider
    /// account](Services::is_provider_account)) while passwords are off. Sign-ins that an older instance made, that
    /// slipped in after startup ended them, or of an account whose identity is at an issuer no longer configured,
    /// stop working here.
    pub(crate) async fn ensure_not_local_user_while_passwords_off(&self, user_id: UserId) -> Result<(), ServiceError> {
        if !self.settings.password_sign_in && !self.is_provider_account(user_id).await? {
            return Err(ServiceError::Unauthenticated);
        }
        Ok(())
    }

    /// Checks the database answers. Used by the readiness probe.
    pub async fn check_database(&self) -> Result<(), ServiceError> {
        store::ping(&self.db).await.map_err(ServiceError::from)
    }

    /// A new UUIDv7 whose time part comes from the injected clock, so IDs sort with `created_at`. IDs made in the
    /// same millisecond by this process sort in the order they were made, so audit entries of one use case, and of
    /// writes in quick succession, read back in order.
    fn new_id(&self, now: Timestamp) -> Uuid {
        let millis = u64::try_from(now.as_millis()).unwrap_or(0);
        let ts = uuid::Timestamp::from_unix(&*self.id_context, millis / 1000, ((millis % 1000) * 1_000_000) as u32);
        Uuid::new_v7(ts)
    }
}
