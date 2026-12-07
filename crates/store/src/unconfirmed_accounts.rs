//! Accounts that never confirmed their address, never signed in and have no working link left, and their deletion.
//!
//! The `DELETE` here is allowed by [Nothing is deleted](../../../docs/dev/engineering-principles.md): an account like
//! this is a sign-up in flight, not domain data. Nobody proved the address or signed in, so nothing in it was made by
//! a person, and keeping it would let anyone fill the database and hold an address or username they don't own.

use domain::{TeamId, Timestamp, UserId};
use sea_orm::sea_query::{Expr, ExprTrait, Query};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, EntityTrait, JoinType, QueryFilter, QueryOrder, QuerySelect, Select,
};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::{
    audit_log, email_confirmation_links, heaps, password_credentials, password_reset_links, team_members, teams, users,
};

/// The personal teams of the accounts that are ended unconfirmed at `now`, joined to their users.
///
/// An account is ended unconfirmed when its address was never confirmed, it never signed in, it has no working
/// email confirmation link and no working password reset link (as `cancel_working_confirmation_links` and
/// `cancel_working_reset_links` define working), and it is a member of exactly one team, its personal team.
fn ended_unconfirmed(now: Timestamp) -> Select<teams::Entity> {
    let now = now.as_millis();
    let confirming = Query::select()
        .column(email_confirmation_links::Column::UserId)
        .from(email_confirmation_links::Entity)
        .and_where(email_confirmation_links::Column::UsedAt.is_null())
        .and_where(email_confirmation_links::Column::CancelledAt.is_null())
        .and_where(email_confirmation_links::Column::ExpiresAt.gt(now))
        .to_owned();
    let resetting = Query::select()
        .column(password_reset_links::Column::UserId)
        .from(password_reset_links::Entity)
        .and_where(password_reset_links::Column::UsedAt.is_null())
        .and_where(password_reset_links::Column::CancelledAt.is_null())
        .and_where(password_reset_links::Column::ExpiresAt.gt(now))
        .to_owned();
    let in_another_team = Query::select()
        .column(team_members::Column::UserId)
        .from(team_members::Entity)
        .join(
            JoinType::InnerJoin,
            teams::Entity,
            Expr::col(teams::Column::Id).equals(team_members::Column::TeamId),
        )
        .cond_where(
            Condition::any()
                .add(teams::Column::PersonalUserId.is_null())
                .add(Expr::col(teams::Column::PersonalUserId).ne(Expr::col(team_members::Column::UserId))),
        )
        .to_owned();
    let in_own_team = Query::select()
        .column(team_members::Column::UserId)
        .from(team_members::Entity)
        .join(
            JoinType::InnerJoin,
            teams::Entity,
            Expr::col(teams::Column::Id)
                .equals(team_members::Column::TeamId)
                .and(Expr::col(teams::Column::PersonalUserId).equals(team_members::Column::UserId)),
        )
        .to_owned();
    teams::Entity::find()
        .join(
            JoinType::InnerJoin,
            teams::Entity::belongs_to(users::Entity)
                .from(teams::Column::PersonalUserId)
                .to(users::Column::Id)
                .into(),
        )
        .filter(users::Column::UnconfirmedSince.is_not_null())
        .filter(users::Column::LastSignInAt.is_null())
        .filter(users::Column::Id.not_in_subquery(confirming))
        .filter(users::Column::Id.not_in_subquery(resetting))
        .filter(users::Column::Id.not_in_subquery(in_another_team))
        .filter(users::Column::Id.in_subquery(in_own_team))
}

/// Lists up to `limit` accounts that are ended unconfirmed at `now`, oldest `unconfirmed_since` first, each with its
/// personal team.
pub async fn list_ended_unconfirmed_accounts(
    db: &impl ConnectionTrait,
    now: Timestamp,
    limit: u64,
) -> Result<Vec<(UserId, TeamId)>, StoreError> {
    let rows: Vec<(String, String)> = ended_unconfirmed(now)
        .select_only()
        .column(users::Column::Id)
        .column(teams::Column::Id)
        .order_by_asc(users::Column::UnconfirmedSince)
        .order_by_asc(users::Column::Id)
        .limit(limit)
        .into_tuple()
        .all(db)
        .await?;
    rows.into_iter()
        .map(|(user, team)| {
            let read = RowReader {
                table: "users",
                id: &user,
            };
            Ok((
                UserId::from_uuid(read.uuid(&user)?),
                TeamId::from_uuid(read.uuid(&team)?),
            ))
        })
        .collect()
}

/// Deletes the account and its personal team with the team's audit entries, heap, membership and the account's
/// password and links, if it is still ended unconfirmed at `now` once the team is locked. Returns `false` when it
/// isn't, or is already gone.
///
/// Run it in a transaction. The team lock puts it in turn with making a confirmation or reset link for the account:
/// that either commits first and is seen here, or waits until the account is gone.
pub async fn delete_unconfirmed_account(
    db: &impl ConnectionTrait,
    user_id: UserId,
    team_id: TeamId,
    now: Timestamp,
) -> Result<bool, StoreError> {
    let user = id_to_db(user_id.as_uuid());
    let team = id_to_db(team_id.as_uuid());
    if crate::teams::lock_team(db, team_id).await?.is_none() {
        return Ok(false);
    }
    let still_ended = ended_unconfirmed(now)
        .select_only()
        .column(users::Column::Id)
        .filter(users::Column::Id.eq(user.as_str()))
        .filter(teams::Column::Id.eq(team.as_str()))
        .into_tuple::<String>()
        .one(db)
        .await?
        .is_some();
    if !still_ended {
        return Ok(false);
    }
    audit_log::Entity::delete_many()
        .filter(audit_log::Column::TeamId.eq(team.as_str()))
        .exec(db)
        .await?;
    email_confirmation_links::Entity::delete_many()
        .filter(email_confirmation_links::Column::UserId.eq(user.as_str()))
        .exec(db)
        .await?;
    password_reset_links::Entity::delete_many()
        .filter(password_reset_links::Column::UserId.eq(user.as_str()))
        .exec(db)
        .await?;
    password_credentials::Entity::delete_many()
        .filter(password_credentials::Column::UserId.eq(user.as_str()))
        .exec(db)
        .await?;
    team_members::Entity::delete_many()
        .filter(team_members::Column::TeamId.eq(team.as_str()))
        .exec(db)
        .await?;
    heaps::Entity::delete_many()
        .filter(heaps::Column::TeamId.eq(team.as_str()))
        .exec(db)
        .await?;
    teams::Entity::delete_by_id(team).exec(db).await?;
    users::Entity::delete_by_id(user).exec(db).await?;
    Ok(true)
}
