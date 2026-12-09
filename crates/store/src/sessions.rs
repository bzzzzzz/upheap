//! Web sign-in sessions. Only a hash of each session token is stored.
//!
//! Sessions are authentication plumbing, not domain data, so ending one deletes its row.
//!
//! A session opened through an OpenID Connect provider may keep the raw ID token, which signing out sends back to the
//! provider as a hint. It can't sign anyone in to Upheap, so it is stored as it is. It stays on the row until sign-out
//! or until the user's sessions are ended, or until the row is swept after it expired, whichever comes first.

use domain::{Timestamp, UserId};
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::sessions;

pub async fn insert_session(
    db: &impl ConnectionTrait,
    token_hash: &str,
    user_id: UserId,
    created_at: Timestamp,
    expires_at: Timestamp,
    id_token: Option<&str>,
) -> Result<(), StoreError> {
    let row = sessions::ActiveModel {
        token_hash: Set(token_hash.to_owned()),
        user_id: Set(id_to_db(user_id.as_uuid())),
        created_at: Set(created_at.as_millis()),
        expires_at: Set(expires_at.as_millis()),
        id_token: Set(id_token.map(str::to_owned)),
    };
    sessions::Entity::insert(row).exec_without_returning(db).await?;
    Ok(())
}

/// A session that has not expired.
#[derive(Debug)]
pub struct LiveSession {
    pub user_id: UserId,
    /// When the session was opened: when the person last signed in, through the provider for a provider account.
    pub created_at: Timestamp,
}

/// The user a session belongs to, or `None` if there is no such session or it expired before `now`.
pub async fn find_session_user(
    db: &impl ConnectionTrait,
    token_hash: &str,
    now: Timestamp,
) -> Result<Option<UserId>, StoreError> {
    Ok(find_live_session(db, token_hash, now)
        .await?
        .map(|session| session.user_id))
}

/// The session with this token hash, or `None` if there is no such session or it expired before `now`.
pub async fn find_live_session(
    db: &impl ConnectionTrait,
    token_hash: &str,
    now: Timestamp,
) -> Result<Option<LiveSession>, StoreError> {
    let row = sessions::Entity::find_by_id(token_hash.to_owned())
        .filter(sessions::Column::ExpiresAt.gt(now.as_millis()))
        .one(db)
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    // The token hash is a secret-derived value, so the row is identified by its user instead.
    let read = RowReader {
        table: "sessions",
        id: &row.user_id,
    };
    Ok(Some(LiveSession {
        user_id: UserId::from_uuid(read.uuid(&row.user_id)?),
        created_at: read.timestamp(row.created_at)?,
    }))
}

/// How many of the user's sessions are still live at `now`.
pub async fn count_live_sessions(
    db: &impl ConnectionTrait,
    user_id: UserId,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let count = sessions::Entity::find()
        .filter(sessions::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(sessions::Column::ExpiresAt.gt(now.as_millis()))
        .count(db)
        .await?;
    Ok(count)
}

/// How many of the user's sessions other than `keep_hash` are still live at `now`.
pub async fn count_live_sessions_except(
    db: &impl ConnectionTrait,
    user_id: UserId,
    keep_hash: &str,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let count = sessions::Entity::find()
        .filter(sessions::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(sessions::Column::TokenHash.ne(keep_hash))
        .filter(sessions::Column::ExpiresAt.gt(now.as_millis()))
        .count(db)
        .await?;
    Ok(count)
}

/// Ends every session of the user, expired ones included, and returns how many rows it deleted.
/// Without an index on `sessions.user_id` (SQLite and Postgres have none) this scans the whole sessions table, not
/// just the user's sessions; a password change is rare enough for that.
pub async fn delete_user_sessions(db: &impl ConnectionTrait, user_id: UserId) -> Result<u64, StoreError> {
    let result = sessions::Entity::delete_many()
        .filter(sessions::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(result.rows_affected)
}

/// Ends a session and returns the ID token it kept, if any. Ending a session that doesn't exist succeeds and returns
/// `None`.
pub async fn delete_session(db: &impl ConnectionTrait, token_hash: &str) -> Result<Option<String>, StoreError> {
    let Some(row) = sessions::Entity::find_by_id(token_hash.to_owned()).one(db).await? else {
        return Ok(None);
    };
    sessions::Entity::delete_by_id(token_hash.to_owned()).exec(db).await?;
    Ok(row.id_token)
}

/// Deletes up to `batch` sessions that expired by `now`, with the ID tokens they kept, and returns how many.
///
/// The keys are read first and then deleted, as for provider sign-ins, so the delete locks rows by key. With no index
/// on `sessions.expires_at` the read scans the table while fewer than `batch` rows have expired; there is about a row
/// per sign-in in a session's lifetime, so that stays small.
pub async fn delete_expired_sessions(db: &impl ConnectionTrait, now: Timestamp, batch: u64) -> Result<u64, StoreError> {
    let expired = sessions::Column::ExpiresAt.lte(now.as_millis());
    let keys: Vec<String> = sessions::Entity::find()
        .select_only()
        .column(sessions::Column::TokenHash)
        .filter(expired.clone())
        .limit(batch)
        .into_tuple()
        .all(db)
        .await?;
    if keys.is_empty() {
        return Ok(0);
    }
    let result = sessions::Entity::delete_many()
        .filter(sessions::Column::TokenHash.is_in(keys))
        .filter(expired)
        .exec(db)
        .await?;
    Ok(result.rows_affected)
}
