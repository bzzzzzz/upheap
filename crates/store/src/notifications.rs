//! What the app tells a person: one row per notification, kept after the person marks it seen.

use domain::notification::NotificationKind;
use domain::{NotificationId, TeamId, Timestamp, UserId};
use sea_orm::ExprTrait;
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::notifications;

/// A notification for one person. The subject columns hold what its kind refers to: a `team_added` has a team and
/// an actor.
#[derive(Debug)]
pub struct Notification {
    pub id: NotificationId,
    pub kind: NotificationKind,
    pub team_id: Option<TeamId>,
    pub actor_id: Option<UserId>,
    pub created_at: Timestamp,
    pub acknowledged_at: Option<Timestamp>,
}

/// Makes an unacknowledged notification for `user_id`.
pub async fn insert_notification(
    db: &impl ConnectionTrait,
    user_id: UserId,
    notification: &Notification,
) -> Result<(), StoreError> {
    let row = notifications::ActiveModel {
        id: Set(id_to_db(notification.id.as_uuid())),
        user_id: Set(id_to_db(user_id.as_uuid())),
        kind: Set(notification.kind.code().to_owned()),
        team_id: Set(notification.team_id.map(|id| id_to_db(id.as_uuid()))),
        actor_id: Set(notification.actor_id.map(|id| id_to_db(id.as_uuid()))),
        created_at: Set(notification.created_at.as_millis()),
        acknowledged_at: Set(notification.acknowledged_at.map(Timestamp::as_millis)),
    };
    notifications::Entity::insert(row).exec_without_returning(db).await?;
    Ok(())
}

/// How many notifications of `user_id` are unacknowledged.
pub async fn count_unacknowledged(db: &impl ConnectionTrait, user_id: UserId) -> Result<u32, StoreError> {
    let count = notifications::Entity::find()
        .filter(notifications::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(notifications::Column::AcknowledgedAt.is_null())
        .count(db)
        .await?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// The latest `limit` notifications of `user_id`: unacknowledged ones first, then acknowledged ones, newest first
/// in each group.
pub async fn list_latest(
    db: &impl ConnectionTrait,
    user_id: UserId,
    limit: u64,
) -> Result<Vec<Notification>, StoreError> {
    notifications::Entity::find()
        .filter(notifications::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .order_by_desc(Expr::col(notifications::Column::AcknowledgedAt).is_null())
        .order_by_desc(notifications::Column::CreatedAt)
        .order_by_desc(notifications::Column::Id)
        .limit(limit)
        .all(db)
        .await?
        .into_iter()
        .map(to_notification)
        .collect()
}

/// Acknowledges `user_id`'s notification `id` at `now`. One already acknowledged keeps its time. Returns `false`
/// when `user_id` has no such notification.
pub async fn acknowledge(
    db: &impl ConnectionTrait,
    user_id: UserId,
    id: NotificationId,
    now: Timestamp,
) -> Result<bool, StoreError> {
    let row = notifications::Entity::find_by_id(id_to_db(id.as_uuid()))
        .filter(notifications::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .one(db)
        .await?;
    if row.is_none() {
        return Ok(false);
    }
    notifications::Entity::update_many()
        .col_expr(notifications::Column::AcknowledgedAt, Expr::value(now.as_millis()))
        .filter(notifications::Column::Id.eq(id_to_db(id.as_uuid())))
        .filter(notifications::Column::AcknowledgedAt.is_null())
        .exec(db)
        .await?;
    Ok(true)
}

/// Acknowledges every unacknowledged notification of `user_id` at `now`.
pub async fn acknowledge_all(db: &impl ConnectionTrait, user_id: UserId, now: Timestamp) -> Result<(), StoreError> {
    notifications::Entity::update_many()
        .col_expr(notifications::Column::AcknowledgedAt, Expr::value(now.as_millis()))
        .filter(notifications::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(notifications::Column::AcknowledgedAt.is_null())
        .exec(db)
        .await?;
    Ok(())
}

fn to_notification(row: notifications::Model) -> Result<Notification, StoreError> {
    let read = RowReader {
        table: "notifications",
        id: &row.id,
    };
    let kind =
        NotificationKind::from_code(&row.kind).ok_or_else(|| read.corrupt(format!("unknown kind {:?}", row.kind)))?;
    Ok(Notification {
        id: NotificationId::from_uuid(read.uuid(&row.id)?),
        kind,
        team_id: row
            .team_id
            .as_deref()
            .map(|raw| read.uuid(raw).map(TeamId::from_uuid))
            .transpose()?,
        actor_id: row
            .actor_id
            .as_deref()
            .map(|raw| read.uuid(raw).map(UserId::from_uuid))
            .transpose()?,
        created_at: read.timestamp(row.created_at)?,
        acknowledged_at: read.optional_timestamp(row.acknowledged_at)?,
    })
}
