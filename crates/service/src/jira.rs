//! The Jira account the operator set the server up with: the check that its token works, and what the API shows of it.

use std::sync::Arc;

use domain::jira::JiraCheckStatus;
use domain::{Duration, Timestamp};
use store::StoreError;
use store::jira_account::JiraAccount;

use crate::{Principal, ServiceError, Services};

/// How long a good check stands before the next tick checks again. A refused or failed check is repeated on every
/// tick.
const RECHECK_AFTER: Duration = Duration::from_minutes(10);

/// The Jira account the server calls Jira as, from the operator's configuration (configuration.md).
#[derive(Clone)]
pub struct JiraSettings {
    client: Arc<jira::Client>,
    /// The site as `url::Url` writes it: the key of its rows in `jira_account`.
    site: String,
}

impl JiraSettings {
    pub fn new(client: Arc<jira::Client>, site: String) -> Self {
        Self { client, site }
    }
}

impl std::fmt::Debug for JiraSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JiraSettings")
            .field("client", &"<redacted>")
            .field("site", &self.site)
            .finish()
    }
}

/// Why the account check didn't end well. The message of each is what `GET /jira` shows.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CheckError {
    #[error("Jira refused the token")]
    Refused(#[source] jira::JiraError),
    /// The message names the cause too (a DNS, TLS or timeout failure), so the operator can tell which it was.
    #[error("{}", with_causes(.0))]
    Failed(jira::JiraError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// The error's message followed by each of its causes, joined by `: `. A cause from `reqwest` names the URL, which
/// holds no credentials (the site has none, configuration refuses them), and never the auth header.
fn with_causes(error: &jira::JiraError) -> String {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

/// The configured site and how its account was last checked.
#[derive(Debug)]
pub struct JiraView {
    pub site: String,
    /// `None` until the first check.
    pub check: Option<JiraCheckView>,
}

#[derive(Debug)]
pub struct JiraCheckView {
    pub status: JiraCheckStatus,
    pub at: Timestamp,
    /// The account, when the check was good.
    pub account: Option<JiraAccountView>,
    pub message: Option<String>,
}

#[derive(Debug)]
pub struct JiraAccountView {
    pub account_id: String,
    pub display_name: String,
}

impl Services {
    /// Checks that the account's token works, unless a check less than ten minutes ago found it did, and stores what
    /// Jira said. Does nothing when Jira isn't set up.
    pub(crate) async fn check_jira_account(&self) -> Result<(), CheckError> {
        let Some(settings) = &self.settings.jira else {
            return Ok(());
        };
        let site = settings.site.as_str();
        if let Some(last) = store::jira_account::find_check(&self.db, site).await?
            && last.status == JiraCheckStatus::Ok
            && self.now().since(last.checked_at) < RECHECK_AFTER
        {
            return Ok(());
        }
        match settings.client.load_myself().await {
            Ok(myself) => {
                let account = JiraAccount {
                    account_id: myself.account_id,
                    display_name: myself.display_name,
                };
                store::jira_account::record_ok(&self.db, site, &account, self.now()).await?;
                Ok(())
            }
            Err(error) => {
                let (status, error) = match error {
                    error @ jira::JiraError::Unauthorized { .. } => {
                        (JiraCheckStatus::Refused, CheckError::Refused(error))
                    }
                    error => (JiraCheckStatus::Failed, CheckError::Failed(error)),
                };
                store::jira_account::record_failure(&self.db, site, status, &error.to_string(), self.now()).await?;
                Err(error)
            }
        }
    }

    /// Stores a failed check with `message`, for a check the tick cut off before it could store its own outcome.
    pub(crate) async fn record_jira_check_cut_off(&self, message: &str) -> Result<(), StoreError> {
        let Some(settings) = &self.settings.jira else {
            return Ok(());
        };
        store::jira_account::record_failure(&self.db, &settings.site, JiraCheckStatus::Failed, message, self.now())
            .await
    }

    /// The configured Jira site and the last check of its account, for any signed-in person. Fails with
    /// [`ServiceError::NotFound`] when Jira isn't set up.
    pub async fn load_jira(&self, _principal: Principal) -> Result<JiraView, ServiceError> {
        let settings = self.settings.jira.as_ref().ok_or(ServiceError::NotFound)?;
        let check = store::jira_account::find_check(&self.db, &settings.site)
            .await?
            .map(|check| JiraCheckView {
                status: check.status,
                at: check.checked_at,
                account: check
                    .account
                    .filter(|_| check.status == JiraCheckStatus::Ok)
                    .map(|account| JiraAccountView {
                        account_id: account.account_id,
                        display_name: account.display_name,
                    }),
                message: check.message,
            });
        Ok(JiraView {
            site: settings.site.clone(),
            check,
        })
    }
}
