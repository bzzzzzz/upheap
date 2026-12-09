//! Identities at an OpenID Connect provider: which user is which subject there (architecture.md, Authentication and
//! authorization). The provider is the issuer string as configured, and the subject is the value of the configured
//! subject claim of the ID token.

use domain::{Timestamp, UserId};
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect,
};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::{user_identities, users};

/// Ties `user_id` to `subject` at `provider`. Fails with [`StoreError::Duplicate`] when that subject already has a
/// user.
pub async fn insert_identity(
    db: &impl ConnectionTrait,
    user_id: UserId,
    provider: &str,
    subject: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = user_identities::ActiveModel {
        user_id: Set(id_to_db(user_id.as_uuid())),
        provider: Set(provider.to_owned()),
        subject: Set(subject.to_owned()),
        created_at: Set(now.as_millis()),
        synced_issued_at: Set(None),
    };
    user_identities::Entity::insert(row).exec_without_returning(db).await?;
    Ok(())
}

/// The user who is `subject` at `provider`, or `None`.
pub async fn find_identity_user(
    db: &impl ConnectionTrait,
    provider: &str,
    subject: &str,
) -> Result<Option<UserId>, StoreError> {
    let row = user_identities::Entity::find()
        .filter(user_identities::Column::Provider.eq(provider))
        .filter(user_identities::Column::Subject.eq(subject))
        .one(db)
        .await?;
    // The subject belongs to a person, so the row is identified by its user instead.
    row.map(|row| {
        let read = RowReader {
            table: "user_identities",
            id: &row.user_id,
        };
        read.uuid(&row.user_id).map(UserId::from_uuid)
    })
    .transpose()
}

/// Re-keys the identity `from_subject` at `provider` to `to_subject`. The row count is ignored: when a concurrent
/// sign-in of the same person moved it first, this is a no-op.
pub async fn move_identity(
    db: &impl ConnectionTrait,
    provider: &str,
    from_subject: &str,
    to_subject: &str,
) -> Result<(), StoreError> {
    user_identities::Entity::update_many()
        .col_expr(user_identities::Column::Subject, Expr::value(to_subject))
        .filter(user_identities::Column::Provider.eq(provider))
        .filter(user_identities::Column::Subject.eq(from_subject))
        .exec(db)
        .await?;
    Ok(())
}

/// Every user with no identity at `provider`, or every user when `provider` is `None`: the local accounts.
pub async fn list_users_without_identity_at(
    db: &impl ConnectionTrait,
    provider: Option<&str>,
) -> Result<Vec<UserId>, StoreError> {
    let mut query = users::Entity::find().select_only().column(users::Column::Id);
    if let Some(provider) = provider {
        let with_identity = Query::select()
            .column(user_identities::Column::UserId)
            .from(user_identities::Entity)
            .and_where(user_identities::Column::Provider.eq(provider))
            .to_owned();
        query = query.filter(users::Column::Id.not_in_subquery(with_identity));
    }
    let ids = query.into_tuple::<String>().all(db).await?;
    ids.into_iter()
        .map(|id| {
            let read = RowReader {
                table: "users",
                id: &id,
            };
            read.uuid(&id).map(UserId::from_uuid)
        })
        .collect()
}

/// How many users have an identity, but none at `provider` (none at all when `provider` is `None`): the accounts of
/// another issuer, among those [`list_users_without_identity_at`] lists.
pub async fn count_users_only_at_other_providers(
    db: &impl ConnectionTrait,
    provider: Option<&str>,
) -> Result<u64, StoreError> {
    let mut other = Query::select()
        .column(user_identities::Column::UserId)
        .from(user_identities::Entity)
        .to_owned();
    if let Some(provider) = provider {
        other.and_where(user_identities::Column::Provider.ne(provider));
    }
    let mut query = users::Entity::find().filter(users::Column::Id.in_subquery(other));
    if let Some(provider) = provider {
        let at_provider = Query::select()
            .column(user_identities::Column::UserId)
            .from(user_identities::Entity)
            .and_where(user_identities::Column::Provider.eq(provider))
            .to_owned();
        query = query.filter(users::Column::Id.not_in_subquery(at_provider));
    }
    Ok(query.count(db).await?)
}

/// The subject `user_id` has at `provider`, or `None` when they have no identity there.
pub async fn find_identity_subject(
    db: &impl ConnectionTrait,
    provider: &str,
    user_id: UserId,
) -> Result<Option<String>, StoreError> {
    let row = user_identities::Entity::find()
        .filter(user_identities::Column::Provider.eq(provider))
        .filter(user_identities::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .one(db)
        .await?;
    Ok(row.map(|row| row.subject))
}

/// The users with an identity at `provider`, each with their subject there.
pub async fn list_identity_subjects(
    db: &impl ConnectionTrait,
    provider: &str,
) -> Result<std::collections::HashMap<UserId, String>, StoreError> {
    let rows = user_identities::Entity::find()
        .filter(user_identities::Column::Provider.eq(provider))
        .all(db)
        .await?;
    rows.into_iter()
        .map(|row| {
            let read = RowReader {
                table: "user_identities",
                id: &row.subject,
            };
            Ok((UserId::from_uuid(read.uuid(&row.user_id)?), row.subject))
        })
        .collect()
}

/// Records that the groups of an ID token issued at `issued_at` (milliseconds since the Unix epoch) are being synced
/// for the identity `subject` at `provider`, unless a token issued later was synced already. Returns whether the
/// token is the newest synced, so its groups apply: `false` for one issued strictly before the recorded one, which
/// leaves the record as it is. The caller holds the lock that serializes the person's syncs, so the read and the
/// write can't interleave with another sync's; the write still only moves forward.
pub async fn advance_synced_issued_at(
    db: &impl ConnectionTrait,
    provider: &str,
    subject: &str,
    issued_at: i64,
) -> Result<bool, StoreError> {
    let synced = user_identities::Entity::find()
        .select_only()
        .column(user_identities::Column::SyncedIssuedAt)
        .filter(user_identities::Column::Provider.eq(provider))
        .filter(user_identities::Column::Subject.eq(subject))
        .into_tuple::<Option<i64>>()
        .one(db)
        .await?
        .flatten();
    if synced.is_some_and(|synced| issued_at < synced) {
        return Ok(false);
    }
    user_identities::Entity::update_many()
        .col_expr(user_identities::Column::SyncedIssuedAt, Expr::value(issued_at))
        .filter(user_identities::Column::Provider.eq(provider))
        .filter(user_identities::Column::Subject.eq(subject))
        .filter(
            Condition::any()
                .add(user_identities::Column::SyncedIssuedAt.is_null())
                .add(user_identities::Column::SyncedIssuedAt.lt(issued_at)),
        )
        .exec(db)
        .await?;
    Ok(true)
}
