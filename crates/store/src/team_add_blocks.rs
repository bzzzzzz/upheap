//! A person's block on a team adding them: a row for the team and the person, made when they leave and ask the team
//! not to add them again. It outlives the membership and goes when they lift it or join through an invite link.

use domain::team::Team;
use domain::{TeamId, Timestamp, UserId};
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::{team_add_blocks, teams};
use crate::teams::to_team;

/// A team a person blocked from adding them, and when.
#[derive(Debug)]
pub struct TeamAddBlock {
    pub team: Team,
    pub created_at: Timestamp,
}

/// Blocks `team_id` from adding `user_id` at `now`. A block already there stays as it is.
pub async fn insert_block(
    db: &impl ConnectionTrait,
    team_id: TeamId,
    user_id: UserId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = team_add_blocks::ActiveModel {
        team_id: Set(id_to_db(team_id.as_uuid())),
        user_id: Set(id_to_db(user_id.as_uuid())),
        created_at: Set(now.as_millis()),
    };
    team_add_blocks::Entity::insert(row)
        .on_conflict_do_nothing_on([team_add_blocks::Column::TeamId, team_add_blocks::Column::UserId])
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// Whether `user_id` has blocked `team_id` from adding them.
pub async fn is_blocked(db: &impl ConnectionTrait, team_id: TeamId, user_id: UserId) -> Result<bool, StoreError> {
    let row = team_add_blocks::Entity::find_by_id((id_to_db(team_id.as_uuid()), id_to_db(user_id.as_uuid())))
        .one(db)
        .await?;
    Ok(row.is_some())
}

/// Lifts the block. Returns `false` when there was none.
pub async fn delete_block(db: &impl ConnectionTrait, team_id: TeamId, user_id: UserId) -> Result<bool, StoreError> {
    let result = team_add_blocks::Entity::delete_many()
        .filter(team_add_blocks::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
        .filter(team_add_blocks::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// The teams `user_id` blocked, newest first, each with its current name and slug.
///
/// There is no index on `user_id`: a person blocks few teams, so the scan is short. Add one if that stops being true.
pub async fn list_blocks(db: &impl ConnectionTrait, user_id: UserId) -> Result<Vec<TeamAddBlock>, StoreError> {
    let rows = team_add_blocks::Entity::find()
        .filter(team_add_blocks::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .order_by_desc(team_add_blocks::Column::CreatedAt)
        .order_by_desc(team_add_blocks::Column::TeamId)
        .all(db)
        .await?;
    let team_rows = teams::Entity::find()
        .filter(teams::Column::Id.is_in(rows.iter().map(|row| row.team_id.clone())))
        .all(db)
        .await?;
    let mut found = team_rows
        .into_iter()
        .map(|row| Ok((row.id.clone(), to_team(row)?)))
        .collect::<Result<std::collections::HashMap<_, _>, StoreError>>()?;
    rows.into_iter()
        .map(|row| {
            let read = RowReader {
                table: "team_add_blocks",
                id: &row.team_id,
            };
            let team = found
                .remove(&row.team_id)
                .ok_or_else(|| read.corrupt("the blocked team is gone".to_owned()))?;
            Ok(TeamAddBlock {
                team,
                created_at: read.timestamp(row.created_at)?,
            })
        })
        .collect()
}
