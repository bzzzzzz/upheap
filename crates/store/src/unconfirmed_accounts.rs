//! Accounts that never confirmed their address, never signed in and have no working link left, and their deletion.
//!
//! The `DELETE` is allowed by [Principles §4](../../../docs/dev/architecture.md#principles).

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
/// An account is ended unconfirmed when its address was never confirmed, it never signed in, it is neither turned off
/// nor an operator, it has no working email confirmation link and no working password reset link (as
/// `cancel_working_confirmation_links` and `cancel_working_reset_links` define working), and it is a member of no team
/// but its own personal one.
fn ended_unconfirmed(now: Timestamp) -> Select<teams::Entity> {
    let now = now.as_millis();
    let confirming = Query::select()
        .expr(Expr::val(1))
        .from(email_confirmation_links::Entity)
        .and_where(
            Expr::col((
                email_confirmation_links::Entity,
                email_confirmation_links::Column::UserId,
            ))
            .equals((users::Entity, users::Column::Id)),
        )
        .and_where(email_confirmation_links::Column::UsedAt.is_null())
        .and_where(email_confirmation_links::Column::CancelledAt.is_null())
        .and_where(email_confirmation_links::Column::ExpiresAt.gt(now))
        .to_owned();
    let resetting = Query::select()
        .expr(Expr::val(1))
        .from(password_reset_links::Entity)
        .and_where(
            Expr::col((password_reset_links::Entity, password_reset_links::Column::UserId))
                .equals((users::Entity, users::Column::Id)),
        )
        .and_where(password_reset_links::Column::UsedAt.is_null())
        .and_where(password_reset_links::Column::CancelledAt.is_null())
        .and_where(password_reset_links::Column::ExpiresAt.gt(now))
        .to_owned();
    let in_another_team = Query::select()
        .expr(Expr::val(1))
        .from(team_members::Entity)
        .join(
            JoinType::InnerJoin,
            teams::Entity,
            Expr::col((teams::Entity, teams::Column::Id)).equals((team_members::Entity, team_members::Column::TeamId)),
        )
        .and_where(
            Expr::col((team_members::Entity, team_members::Column::UserId)).equals((users::Entity, users::Column::Id)),
        )
        .cond_where(
            Condition::any()
                .add(Expr::col((teams::Entity, teams::Column::PersonalUserId)).is_null())
                .add(
                    Expr::col((teams::Entity, teams::Column::PersonalUserId))
                        .ne(Expr::col((team_members::Entity, team_members::Column::UserId))),
                ),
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
        .filter(users::Column::DeactivatedAt.is_null())
        .filter(users::Column::OperatorSince.is_null())
        .filter(Expr::exists(confirming).not())
        .filter(Expr::exists(resetting).not())
        .filter(Expr::exists(in_another_team).not())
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
