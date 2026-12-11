//! The last check of the Jira account the server is set up with: one row per site the server has been set up with.

use domain::Timestamp;
use domain::jira::JiraCheckStatus;
use sea_orm::sea_query::OnConflict;
use sea_orm::{ActiveValue::Set, ConnectionTrait, EntityTrait};

use crate::StoreError;
use crate::codes::RowReader;
use crate::entities::jira_account::{self, Column};

/// The last check of a site's account.
#[derive(Debug)]
pub struct JiraAccountCheck {
    pub status: JiraCheckStatus,
    pub checked_at: Timestamp,
    /// The account Jira named. Kept from the last good check when a later one failed, so it is shown only while
    /// `status` is `Ok`.
    pub account: Option<JiraAccount>,
    pub message: Option<String>,
}

/// A Jira account.
#[derive(Debug)]
pub struct JiraAccount {
    pub account_id: String,
    pub display_name: String,
}

/// Records that Jira accepted the token of `site` at `now` and named `account`.
pub async fn record_ok(
    db: &impl ConnectionTrait,
    site: &str,
    account: &JiraAccount,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = jira_account::ActiveModel {
        site: Set(site.to_owned()),
        status: Set(JiraCheckStatus::Ok.code().to_owned()),
        checked_at: Set(now.as_millis()),
        account_id: Set(Some(account.account_id.clone())),
        display_name: Set(Some(account.display_name.clone())),
        message: Set(None),
    };
    let on_conflict = OnConflict::column(Column::Site)
        .update_columns([
            Column::Status,
            Column::CheckedAt,
            Column::AccountId,
            Column::DisplayName,
            Column::Message,
        ])
        .to_owned();
    jira_account::Entity::insert(row)
        .on_conflict(on_conflict)
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// Records that the check of `site` at `now` ended as `status` (`Refused` or `Failed`) with `message`, leaving the
/// account of an earlier good check as it was.
pub async fn record_failure(
    db: &impl ConnectionTrait,
    site: &str,
    status: JiraCheckStatus,
    message: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = jira_account::ActiveModel {
        site: Set(site.to_owned()),
        status: Set(status.code().to_owned()),
        checked_at: Set(now.as_millis()),
        account_id: Set(None),
        display_name: Set(None),
        message: Set(Some(message.to_owned())),
    };
    let on_conflict = OnConflict::column(Column::Site)
        .update_columns([Column::Status, Column::CheckedAt, Column::Message])
        .to_owned();
    jira_account::Entity::insert(row)
        .on_conflict(on_conflict)
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// The last check of `site`, or `None` when it was never checked.
pub async fn find_check(db: &impl ConnectionTrait, site: &str) -> Result<Option<JiraAccountCheck>, StoreError> {
    let Some(row) = jira_account::Entity::find_by_id(site.to_owned()).one(db).await? else {
        return Ok(None);
    };
    let read = RowReader {
        table: "jira_account",
        id: &row.site,
    };
    let status = JiraCheckStatus::from_code(&row.status)
        .ok_or_else(|| read.corrupt(format!("unknown status {:?}", row.status)))?;
    let account = match (row.account_id, row.display_name) {
        (Some(account_id), Some(display_name)) => Some(JiraAccount {
            account_id,
            display_name,
        }),
        (None, None) => None,
        _ => return Err(read.corrupt("account_id and display_name are not both set".to_owned())),
    };
    Ok(Some(JiraAccountCheck {
        status,
        checked_at: read.timestamp(row.checked_at)?,
        account,
        message: row.message,
    }))
}
