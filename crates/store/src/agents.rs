//! A person's agents (`agents`), one per person and name, and the heaps each takes work from besides the person's
//! default set (`agent_own_heaps`). A claim that names an agent makes it and stamps `last_claim_at`. An agent taken
//! out keeps its row with `removed_at` set, since runs refer to it; naming it again brings it back.

use domain::agent::Agent;
use domain::oauth::DeviceName;
use domain::{AgentId, HeapId, Timestamp, UserId};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    TryInsertResult,
};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::{agent_own_heaps, agents};

const TABLE: &str = "agents";

/// The id of `user_id`'s agent named `name`, made with `new_id` at `now` when there is none, and brought back when it
/// was removed. Two calls that race to
/// make it leave one row: the insert does nothing on a conflict and the row is read back.
pub async fn find_or_insert_agent(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &DeviceName,
    new_id: AgentId,
    now: Timestamp,
) -> Result<AgentId, StoreError> {
    if let Some(row) = find_agent_row(db, user_id, name.as_str(), false).await? {
        let id = row_agent_id(&row)?;
        if row.removed_at.is_some() {
            agents::Entity::update_many()
                .col_expr(agents::Column::RemovedAt, Expr::value(None::<i64>))
                .filter(agents::Column::Id.eq(row.id))
                .exec(db)
                .await?;
        }
        return Ok(id);
    }
    let row = agents::ActiveModel {
        id: Set(id_to_db(new_id.as_uuid())),
        user_id: Set(id_to_db(user_id.as_uuid())),
        name: Set(name.as_str().to_owned()),
        created_at: Set(now.as_millis()),
        last_claim_at: Set(None),
        removed_at: Set(None),
    };
    agents::Entity::insert(row)
        .on_conflict_do_nothing_on([agents::Column::UserId, agents::Column::Name])
        .exec_without_returning(db)
        .await?;
    // A row the insert lost to is committed by now. A locking read sees it: on MySQL (REPEATABLE READ) a plain read
    // would use the snapshot of the read above, from before that commit.
    read_agent_id(db, user_id, name.as_str(), true).await?.ok_or_else(|| {
        RowReader {
            table: TABLE,
            id: name.as_str(),
        }
        .corrupt("an agent made a moment ago is gone".to_owned())
    })
}

/// Whether `user_id` has an agent named `name` that is not removed.
pub async fn has_live_agent(db: &impl ConnectionTrait, user_id: UserId, name: &DeviceName) -> Result<bool, StoreError> {
    Ok(find_agent_row(db, user_id, name.as_str(), false)
        .await?
        .is_some_and(|row| row.removed_at.is_none()))
}

/// How many agents of `user_id` are not removed.
pub async fn count_live_agents(db: &impl ConnectionTrait, user_id: UserId) -> Result<usize, StoreError> {
    let count = agents::Entity::find()
        .filter(agents::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(agents::Column::RemovedAt.is_null())
        .count(db)
        .await?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

/// Says the agent was heard asking for work at `now`.
pub async fn set_last_claim_at(db: &impl ConnectionTrait, agent_id: AgentId, now: Timestamp) -> Result<(), StoreError> {
    agents::Entity::update_many()
        .col_expr(agents::Column::LastClaimAt, Expr::value(now.as_millis()))
        .filter(agents::Column::Id.eq(id_to_db(agent_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// The id of `user_id`'s agent named exactly `name`, removed or not. Looked up as a plain string, so a name no claim
/// would accept finds nothing.
pub async fn find_agent_by_name(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &str,
) -> Result<Option<AgentId>, StoreError> {
    find_agent_row(db, user_id, name, false)
        .await?
        .map(|row| row_agent_id(&row))
        .transpose()
}

async fn read_agent_id(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &str,
    lock: bool,
) -> Result<Option<AgentId>, StoreError> {
    find_agent_row(db, user_id, name, lock)
        .await?
        .map(|row| row_agent_id(&row))
        .transpose()
}

async fn find_agent_row(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &str,
    lock: bool,
) -> Result<Option<agents::Model>, StoreError> {
    let query = agents::Entity::find()
        .filter(agents::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(agents::Column::Name.eq(name));
    Ok(crate::items::shared_if(query, lock).one(db).await?)
}

fn row_agent_id(row: &agents::Model) -> Result<AgentId, StoreError> {
    let read = RowReader {
        table: TABLE,
        id: &row.id,
    };
    Ok(AgentId::from_uuid(read.uuid(&row.id)?))
}

/// Locks the agent's row against other locks until the transaction ends (as [`crate::heaps::lock_heap`] does a heap's)
/// and says whether it is removed. A row that is gone counts as removed. Two writers of the agent's own heaps meet
/// here: take it after any heap locks, before reading the own rows.
pub async fn lock_agent(db: &impl ConnectionTrait, agent_id: AgentId) -> Result<bool, StoreError> {
    let row = agents::Entity::find_by_id(id_to_db(agent_id.as_uuid()))
        .lock_exclusive()
        .one(db)
        .await?;
    Ok(row.is_none_or(|row| row.removed_at.is_some()))
}

/// Marks the agent removed at `now`. Returns whether it changed: false when it already was.
pub async fn remove_agent(db: &impl ConnectionTrait, agent_id: AgentId, now: Timestamp) -> Result<bool, StoreError> {
    let result = agents::Entity::update_many()
        .col_expr(agents::Column::RemovedAt, Expr::value(now.as_millis()))
        .filter(agents::Column::Id.eq(id_to_db(agent_id.as_uuid())))
        .filter(agents::Column::RemovedAt.is_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// `user_id`'s agents that are not removed, ordered by name then id. Reads them all at once: a person runs loops on a few hosts.
pub async fn list_agents(db: &impl ConnectionTrait, user_id: UserId) -> Result<Vec<Agent>, StoreError> {
    agents::Entity::find()
        .filter(agents::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(agents::Column::RemovedAt.is_null())
        .order_by_asc(agents::Column::Name)
        .order_by_asc(agents::Column::Id)
        .all(db)
        .await?
        .into_iter()
        .map(|row| {
            let read = RowReader {
                table: TABLE,
                id: &row.id,
            };
            Ok(Agent {
                id: AgentId::from_uuid(read.uuid(&row.id)?),
                user_id: UserId::from_uuid(read.uuid(&row.user_id)?),
                name: DeviceName::parse(&row.name)
                    .ok()
                    .flatten()
                    .ok_or_else(|| read.corrupt(format!("invalid name {:?}", row.name)))?,
                created_at: read.timestamp(row.created_at)?,
                last_claim_at: read.optional_timestamp(row.last_claim_at)?,
            })
        })
        .collect()
}

/// The heaps in `agent_id`'s own set. As [`list_all_own_heaps`], they are read all at once, and the order is not
/// defined.
pub async fn list_own_heaps(db: &impl ConnectionTrait, agent_id: AgentId) -> Result<Vec<HeapId>, StoreError> {
    read_own_heaps(db, vec![id_to_db(agent_id.as_uuid())], false).await
}

/// [`list_own_heaps`] as a locking read, as [`list_all_own_heaps`] with `lock`: it sees what a concurrent
/// transaction committed, not the transaction's snapshot.
pub async fn list_own_heaps_locking(db: &impl ConnectionTrait, agent_id: AgentId) -> Result<Vec<HeapId>, StoreError> {
    read_own_heaps(db, vec![id_to_db(agent_id.as_uuid())], true).await
}

/// The heaps in the own sets of all of `user_id`'s agents; a heap in two sets comes twice. The order is not defined.
/// `lock` makes both reads locking reads, as [`crate::agent_heaps::list_agent_heaps_locking`] is: the agents are
/// read first, since MySQL wouldn't lock a subquery and would read it from the transaction's snapshot.
///
/// Reads them all at once: a person has a few agents, each with a few heaps, tens of rows at most.
pub async fn list_all_own_heaps(
    db: &impl ConnectionTrait,
    user_id: UserId,
    lock: bool,
) -> Result<Vec<HeapId>, StoreError> {
    let query = agents::Entity::find().filter(agents::Column::UserId.eq(id_to_db(user_id.as_uuid())));
    let agent_ids: Vec<String> = crate::items::shared_if(query, lock)
        .all(db)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect();
    if agent_ids.is_empty() {
        return Ok(Vec::new());
    }
    read_own_heaps(db, agent_ids, lock).await
}

async fn read_own_heaps(
    db: &impl ConnectionTrait,
    agent_ids: Vec<String>,
    lock: bool,
) -> Result<Vec<HeapId>, StoreError> {
    let query = agent_own_heaps::Entity::find()
        .filter(agent_own_heaps::Column::AgentId.is_in(agent_ids))
        .filter(agent_own_heaps::Column::RemovedAt.is_null());
    crate::items::shared_if(query, lock)
        .all(db)
        .await?
        .into_iter()
        .map(|row| {
            let read = RowReader {
                table: "agent_own_heaps",
                id: &row.agent_id,
            };
            Ok(HeapId::from_uuid(read.uuid(&row.heap_id)?))
        })
        .collect()
}

/// Puts `heap_id` in `agent_id`'s own set at `now`. Returns whether it changed: false when it was already in,
/// including when a concurrent write inserted the row first.
pub async fn add_own_heap(
    db: &impl ConnectionTrait,
    agent_id: AgentId,
    heap_id: HeapId,
    now: Timestamp,
) -> Result<bool, StoreError> {
    use agent_own_heaps::Column;
    let (agent, heap) = (id_to_db(agent_id.as_uuid()), id_to_db(heap_id.as_uuid()));
    let stored = agent_own_heaps::Entity::find_by_id((agent.clone(), heap.clone()))
        .one(db)
        .await?;
    match stored {
        Some(row) if row.removed_at.is_none() => Ok(false),
        Some(_) => {
            agent_own_heaps::Entity::update_many()
                .col_expr(Column::AddedAt, now.as_millis().into())
                .col_expr(Column::RemovedAt, Expr::value(None::<i64>))
                .filter(Column::AgentId.eq(agent))
                .filter(Column::HeapId.eq(heap))
                .exec(db)
                .await?;
            Ok(true)
        }
        None => {
            let row = agent_own_heaps::ActiveModel {
                agent_id: Set(agent),
                heap_id: Set(heap),
                added_at: Set(now.as_millis()),
                removed_at: Set(None),
            };
            let inserted = agent_own_heaps::Entity::insert(row)
                .on_conflict_do_nothing_on([Column::AgentId, Column::HeapId])
                .exec_without_returning(db)
                .await?;
            Ok(matches!(inserted, TryInsertResult::Inserted(_)))
        }
    }
}

/// Takes `heap_id` out of `agent_id`'s own set at `now`. Returns whether it changed: false when it wasn't in.
pub async fn remove_own_heap(
    db: &impl ConnectionTrait,
    agent_id: AgentId,
    heap_id: HeapId,
    now: Timestamp,
) -> Result<bool, StoreError> {
    use agent_own_heaps::Column;
    let result = agent_own_heaps::Entity::update_many()
        .col_expr(Column::RemovedAt, now.as_millis().into())
        .filter(Column::AgentId.eq(id_to_db(agent_id.as_uuid())))
        .filter(Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .filter(Column::RemovedAt.is_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}
