//! The Jira account the operator set the server up with: the check that its token works, and what the API shows of it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use domain::audit::{AuditAction, AuditField};
use domain::item::{Need, StateKind};
use domain::jira::JiraCheckStatus;
use domain::permission::Permission;
use domain::user::Email;
use domain::validation::Field;
use domain::{Duration, HeapId, Timestamp, ValidationError};
use jiff::tz::TimeZone;
use serde_json::json;
use store::jira_account::JiraAccount;
use store::jira_links::NewHeapLink;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::{HeapAccess, authorize_heap};
pub use crate::jira_push::PushSummary;
use crate::teams::{HeapView, load_heap_view};
use crate::tick::{Job, JobOutcome};
use crate::{Principal, ServiceError, Services};

/// The issue type new child issues get when the link names none.
const DEFAULT_ISSUE_TYPE: &str = "Task";
/// The longest issue type name, in characters: what the link stores.
const MAX_ISSUE_TYPE_CHARS: usize = 255;
/// The hierarchy level of an epic in Jira's issue type hierarchy.
const EPIC_LEVEL: i32 = 1;

/// How long a good check stands before the next tick checks again. A refused or failed check is repeated on every
/// tick.
const RECHECK_AFTER: Duration = Duration::from_minutes(10);

/// The Jira account the server calls Jira as, from the operator's configuration (configuration.md).
#[derive(Clone)]
pub struct JiraSettings {
    pub(crate) client: Arc<jira::Client>,
    /// The site as `url::Url` writes it: the key of its rows in `jira_account`.
    site: String,
    /// The person the Jira account belongs to: only they link, unlink and sync, and the sync acts for them.
    pub(crate) owner: Email,
}

impl JiraSettings {
    pub fn new(client: Arc<jira::Client>, site: String, owner: Email) -> Self {
        Self { client, site, owner }
    }
}

impl std::fmt::Debug for JiraSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JiraSettings")
            .field("client", &"<redacted>")
            .field("site", &self.site)
            .field("owner", &self.owner)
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
pub(crate) fn with_causes(error: &jira::JiraError) -> String {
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
                    error @ (jira::JiraError::Unauthorized { .. } | jira::JiraError::Forbidden { .. }) => {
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

/// A heap's link to a Jira epic, as the heap shows it to its members.
#[derive(Clone, Debug)]
pub struct HeapJiraLink {
    pub epic_key: String,
    /// The epic's page on the Jira site.
    pub url: String,
    /// When a push last finished with an item pushed and no error; `None` before the first.
    pub last_pass_at: Option<Timestamp>,
    /// What the last push that touched the link got wrong; `None` after one that went well.
    pub last_error: Option<String>,
}

/// The links of those of `heap_ids` that have one, in one query. None when Jira isn't set up (`jira_site` is
/// `None`), which the heap shows as no link.
pub(crate) async fn load_heap_jira_links(
    db: &impl ConnectionTrait,
    jira_site: Option<&str>,
    heap_ids: &[HeapId],
) -> Result<HashMap<HeapId, HeapJiraLink>, StoreError> {
    let Some(site) = jira_site else {
        return Ok(HashMap::new());
    };
    Ok(store::jira_links::list_heap_links(db, heap_ids)
        .await?
        .into_iter()
        .map(|(heap_id, link)| {
            let view = HeapJiraLink {
                url: format!("{site}browse/{}", link.epic_key),
                epic_key: link.epic_key,
                last_pass_at: link.last_pass_at,
                last_error: link.last_error,
            };
            (heap_id, view)
        })
        .collect())
}

/// [`load_heap_jira_links`] for one heap.
pub(crate) async fn load_heap_jira_link(
    db: &impl ConnectionTrait,
    jira_site: Option<&str>,
    heap_id: HeapId,
) -> Result<Option<HeapJiraLink>, StoreError> {
    Ok(load_heap_jira_links(db, jira_site, &[heap_id]).await?.remove(&heap_id))
}

impl Services {
    /// The Jira site's address as `url::Url` writes it, ending in `/`, when Jira is set up.
    pub(crate) fn jira_site(&self) -> Option<&str> {
        self.settings.jira.as_ref().map(|jira| jira.site.as_str())
    }

    /// Checks that the caller may link, unlink and sync `heap_id`: Jira is set up ([`ServiceError::NotFound`]
    /// otherwise), the caller's account is the owner's, and they hold [`Permission::ConfigureHeap`] on the heap, the
    /// permission `update_heap` asks for ([`ServiceError::Forbidden`] otherwise). An agent acting for the owner passes
    /// like the owner. Archived heaps pass.
    async fn authorize_jira_owner(
        &self,
        db: &impl ConnectionTrait,
        principal: Principal,
        heap_id: HeapId,
    ) -> Result<(&JiraSettings, HeapAccess), ServiceError> {
        let settings = self.settings.jira.as_ref().ok_or(ServiceError::NotFound)?;
        let access = authorize_heap(db, principal, heap_id, Permission::ConfigureHeap).await?;
        let user = store::users::find_user(db, principal.user_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        if user.email != settings.owner {
            return Err(ServiceError::Forbidden(Permission::ConfigureHeap));
        }
        Ok((settings, access))
    }

    /// Links the heap to the Jira epic `epic_key` (trimmed and upper-cased), or moves its link to it, with new child
    /// issues of type `issue_type` (`Task` when `None`), and marks every item of the heap that isn't closed to be
    /// pushed. The epic must exist for the server's account ([`ServiceError::JiraEpicNotFound`]) and be an epic
    /// ([`ServiceError::JiraNotAnEpic`]); any other Jira failure is [`ServiceError::JiraUnavailable`]. The issue type
    /// is checked for empty and too long ([`ValidationError`]); whether Jira knows it isn't checked here: an unknown
    /// one shows as the first push's error. The same holds for the names in `priority_map`, the priority names that
    /// replace the defaults; they and the time zone (UTC when it has no IANA name) are stored on the link, and the
    /// time zone is the one the push writes dates in. Writes a `jira_linked` entry. The view is the
    /// heap as `load_heap` shows it.
    pub async fn link_heap_to_jira_epic(
        &self,
        principal: Principal,
        heap_id: HeapId,
        epic_key: &str,
        issue_type: Option<&str>,
        priority_map: BTreeMap<Need, String>,
        time_zone: &TimeZone,
    ) -> Result<HeapView, ServiceError> {
        let (settings, _) = self.authorize_jira_owner(&self.db, principal, heap_id).await?;
        let epic_key = epic_key.trim().to_uppercase();
        let issue_type = issue_type.map_or(DEFAULT_ISSUE_TYPE, str::trim);
        let field = Field::IssueType;
        if issue_type.is_empty() {
            return Err(ValidationError::Empty { field }.into());
        }
        if issue_type.chars().count() > MAX_ISSUE_TYPE_CHARS {
            return Err(ValidationError::TooLong {
                field,
                max: MAX_ISSUE_TYPE_CHARS,
            }
            .into());
        }
        let epic = match settings.client.load_issue(&epic_key, "issuetype,project").await {
            Ok(epic) => epic,
            Err(jira::JiraError::NotFound) => return Err(ServiceError::JiraEpicNotFound { key: epic_key }),
            Err(error) => return Err(unavailable(&error)),
        };
        let (Some(epic_type), Some(project)) = (epic.fields.issue_type, epic.fields.project) else {
            return Err(ServiceError::JiraUnavailable {
                message: format!("Jira's answer for {epic_key} has no issue type or project"),
            });
        };
        if epic_type.hierarchy_level != EPIC_LEVEL {
            return Err(ServiceError::JiraNotAnEpic {
                key: epic_key,
                issue_type: epic_type.name,
            });
        }

        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // Locked first, as an item write locks it, so an item written at the same time is either marked by its own
        // entry (the link was seen) or among the open items listed below (it committed before this lock).
        store::heaps::lock_heap(&txn, heap_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let (_, access) = self.authorize_jira_owner(&txn, principal, heap_id).await?;
        let now = self.now();
        let before = store::jira_links::find_heap_link(&txn, heap_id).await?;
        let link = NewHeapLink {
            heap_id,
            linked_by: principal.user_id,
            epic_key: &epic.key,
            epic_id: &epic.id,
            project_id: &project.id,
            issue_type,
            priority_map: &priority_map,
            time_zone: time_zone.iana_name(),
        };
        store::jira_links::upsert_heap_link(&txn, &link, now).await?;
        // Linking again to what the heap is linked to changes nothing to record, but still marks the open items.
        let unchanged = before
            .as_ref()
            .is_some_and(|before| before.epic_key == epic.key && before.issue_type == issue_type);
        if !unchanged {
            let entry = self.heap_audit_entry(
                principal,
                &access.heap,
                AuditAction::JiraLinked,
                json!({ AuditField::JiraEpic.code(): { "before": before.map(|link| link.epic_key), "after": epic.key } }),
                now,
            );
            store::audit::insert_audit_entry(&txn, &entry).await?;
        }
        let items: Vec<_> = store::items::list_items_in_states(&txn, heap_id, &StateKind::OPEN)
            .await?
            .into_iter()
            .map(|item| item.id)
            .collect();
        store::jira_outbox::mark_items(&txn, &items, now, store::jira_outbox::Mark::Bulk).await?;
        let view = load_heap_view(
            &txn,
            self.jira_site(),
            access.heap,
            access.membership.role,
            principal.user_id,
            now,
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(%heap_id, user_id = %principal.user_id, epic_key = %epic.key, items = items.len(), "heap linked to a Jira epic");
        Ok(view)
    }

    /// Unlinks the heap from its Jira epic: its link row stays, marked unlinked, and a link again revives it. The
    /// issues stay in Jira, and so do their links to the items, so linking again to any epic reuses them. Outbox rows
    /// are left: the next push drops them. Writes a `jira_unlinked` entry. A heap with no link is
    /// [`ServiceError::JiraNotLinked`].
    pub async fn unlink_heap_from_jira_epic(&self, principal: Principal, heap_id: HeapId) -> Result<(), ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // Locked first, as every write to the heap does, so this can't deadlock with one that holds the heap's row
        // and reads the link (a slug change, an item write).
        store::heaps::lock_heap(&txn, heap_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let (_, access) = self.authorize_jira_owner(&txn, principal, heap_id).await?;
        let link = store::jira_links::find_heap_link(&txn, heap_id)
            .await?
            .ok_or(ServiceError::JiraNotLinked)?;
        let now = self.now();
        store::jira_links::unlink_heap_link(&txn, heap_id, now).await?;
        let entry = self.heap_audit_entry(
            principal,
            &access.heap,
            AuditAction::JiraUnlinked,
            json!({ AuditField::JiraEpic.code(): { "before": link.epic_key, "after": null } }),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(%heap_id, user_id = %principal.user_id, epic_key = %link.epic_key, "heap unlinked from its Jira epic");
        Ok(())
    }

    /// Runs the Jira tick job now, under its lease and budget, and returns what the push did. It pushes every
    /// linked heap's rows, not only this heap's: every link belongs to the same owner. A heap with no link is
    /// [`ServiceError::JiraNotLinked`]; a job another run holds is [`ServiceError::JiraSyncRunning`]; one that failed on Jira
    /// is [`ServiceError::JiraUnavailable`] with its error, and one that failed on the database a storage error.
    pub async fn sync_jira(&self, principal: Principal, heap_id: HeapId) -> Result<PushSummary, ServiceError> {
        self.authorize_jira_owner(&self.db, principal, heap_id).await?;
        store::jira_links::find_heap_link(&self.db, heap_id)
            .await?
            .ok_or(ServiceError::JiraNotLinked)?;
        let run = self.run_job(Job::Jira).await;
        match (run.outcome, run.error) {
            (JobOutcome::Busy, _) => Err(ServiceError::JiraSyncRunning),
            (JobOutcome::Failed, Some(error)) => match error.into_storage_error() {
                Ok(error) => Err(error.into()),
                Err(error) => Err(ServiceError::JiraUnavailable {
                    message: error.to_string(),
                }),
            },
            (JobOutcome::Failed, None) => Err(ServiceError::JiraUnavailable {
                message: "the sync failed without saying why".to_owned(),
            }),
            (JobOutcome::Ran, _) => Ok(run.pushed),
        }
    }
}

fn unavailable(error: &jira::JiraError) -> ServiceError {
    ServiceError::JiraUnavailable {
        message: with_causes(error),
    }
}
