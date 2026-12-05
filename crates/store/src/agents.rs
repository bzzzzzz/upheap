//! A person's agents (`agents`), one per person and name, and the heaps each takes work from besides the person's
//! default set (`agent_own_heaps`). A claim that names an agent makes it and stamps `last_claim_at`.

use domain::agent::Agent;
use domain::oauth::DeviceName;
use domain::{AgentId, HeapId, Timestamp, UserId};
use sea_orm::sea_query::Expr;
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::{agent_own_heaps, agents};

const TABLE: &str = "agents";

/// The id of `user_id`'s agent named `name`, made with `new_id` at `now` when there is none. Two calls that race to
/// make it leave one row: the insert does nothing on a conflict and the row is read back.
pub async fn find_or_insert_agent(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &DeviceName,
    new_id: AgentId,
    now: Timestamp,
) -> Result<AgentId, StoreError> {
    if let Some(id) = find_agent_by_name(db, user_id, name.as_str()).await? {
        return Ok(id);
    }
    let row = agents::ActiveModel {
        id: Set(id_to_db(new_id.as_uuid())),
        user_id: Set(id_to_db(user_id.as_uuid())),
        name: Set(name.as_str().to_owned()),
        created_at: Set(now.as_millis()),
        last_claim_at: Set(None),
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

/// Says the agent was heard asking for work at `now`.
pub async fn set_last_claim_at(db: &impl ConnectionTrait, agent_id: AgentId, now: Timestamp) -> Result<(), StoreError> {
    agents::Entity::update_many()
        .col_expr(agents::Column::LastClaimAt, Expr::value(now.as_millis()))
        .filter(agents::Column::Id.eq(id_to_db(agent_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// The id of `user_id`'s agent named exactly `name`. Looked up as a plain string, so a name no claim would accept
/// finds nothing.
pub async fn find_agent_by_name(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &str,
) -> Result<Option<AgentId>, StoreError> {
    read_agent_id(db, user_id, name, false).await
}

async fn read_agent_id(
    db: &impl ConnectionTrait,
    user_id: UserId,
    name: &str,
    lock: bool,
) -> Result<Option<AgentId>, StoreError> {
    let query = agents::Entity::find()
        .filter(agents::Column::UserId.eq(id_to_db(user_id.as_uuid())))
        .filter(agents::Column::Name.eq(name));
    let row = crate::items::shared_if(query, lock).one(db).await?;
    row.map(|row| {
        let read = RowReader {
            table: TABLE,
            id: &row.id,
        };
        Ok(AgentId::from_uuid(read.uuid(&row.id)?))
    })
    .transpose()
}

/// `user_id`'s agents, ordered by name then id. Reads them all at once: a person runs loops on a few hosts.
pub async fn list_agents(db: &impl ConnectionTrait, user_id: UserId) -> Result<Vec<Agent>, StoreError> {
    agents::Entity::find()
        .filter(agents::Column::UserId.eq(id_to_db(user_id.as_uuid())))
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
