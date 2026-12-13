//! The audit log. Insert-only: there is no update or delete function, on purpose.

use domain::audit::{AuditAction, AuditField, AuditSource, EntityType};
use domain::{HeapId, InviteLinkId, ItemId, RunId, TeamId, Timestamp, UserId};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait, ExprTrait, QueryFilter, QueryOrder,
    QuerySelect, sea_query::Expr,
};
use std::collections::HashMap;
use uuid::Uuid;

use crate::StoreError;
use crate::codes::{IN_LIST_CHUNK, RowReader, id_to_db};
use crate::entities::audit_log;
use crate::jira_outbox;

const TABLE: &str = "audit_log";

/// One audit entry to record. Insert it in the same transaction as the change it describes.
#[derive(Clone, Debug)]
pub struct NewAuditEntry {
    pub id: Uuid,
    pub team_id: TeamId,
    /// `None` for team-level actions.
    pub heap_id: Option<HeapId>,
    pub actor: UserId,
    pub action: AuditAction,
    pub entity_type: EntityType,
    pub entity_id: Uuid,
    /// Changed fields as `{"field": {"before": …, "after": …}}`, or the created values. Never contains secrets.
    pub diff: serde_json::Value,
    /// The run the change was made in, when an agent made it.
    pub run_id: Option<RunId>,
    /// Where the change came from, when not from a person or an agent in the app.
    pub source: Option<AuditSource>,
    pub created_at: Timestamp,
}

/// Records `entry`, and marks its item for Jira when the item is in a linked heap ([`jira_outbox::mark_for_entries`]).
pub async fn insert_audit_entry(db: &impl ConnectionTrait, entry: &NewAuditEntry) -> Result<(), StoreError> {
    audit_log::Entity::insert(to_row(entry))
        .exec_without_returning(db)
        .await?;
    jira_outbox::mark_for_entries(db, std::slice::from_ref(entry)).await
}

fn to_row(entry: &NewAuditEntry) -> audit_log::ActiveModel {
    audit_log::ActiveModel {
        id: Set(id_to_db(&entry.id)),
        team_id: Set(id_to_db(entry.team_id.as_uuid())),
        heap_id: Set(entry.heap_id.map(|h| id_to_db(h.as_uuid()))),
        actor_user_id: Set(id_to_db(entry.actor.as_uuid())),
        action: Set(entry.action.code().to_owned()),
        entity_type: Set(entry.entity_type.code().to_owned()),
        entity_id: Set(id_to_db(&entry.entity_id)),
        diff: Set(entry.diff.to_string()),
        run_id: Set(entry.run_id.map(|run| id_to_db(run.as_uuid()))),
        source: Set(entry.source.map(|source| source.code().to_owned())),
        created_at: Set(entry.created_at.as_millis()),
    }
}

/// Records `entries`, as [`insert_audit_entry`] does each, in a few statements.
pub async fn insert_audit_entries(db: &impl ConnectionTrait, entries: &[NewAuditEntry]) -> Result<(), StoreError> {
    // Well under the bind-parameter limits of SQLite and MySQL at 11 columns a row.
    const CHUNK: usize = 500;
    for chunk in entries.chunks(CHUNK) {
        audit_log::Entity::insert_many(chunk.iter().map(to_row))
            .exec_without_returning(db)
            .await?;
    }
    jira_outbox::mark_for_entries(db, entries).await
}

/// A recorded audit entry, as read back.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditEntry {
    pub id: Uuid,
    pub team_id: TeamId,
    /// `None` for team-level actions.
    pub heap_id: Option<HeapId>,
    pub actor: UserId,
    pub action: AuditAction,
    pub entity_type: EntityType,
    pub entity_id: Uuid,
    /// As written: see [`NewAuditEntry::diff`].
    pub diff: serde_json::Value,
    /// The run the change was made in, when an agent made it.
    pub run_id: Option<RunId>,
    /// Where the change came from, when not from a person or an agent in the app.
    pub source: Option<AuditSource>,
    pub created_at: Timestamp,
}

/// Which part of a team's log to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditScope<'a> {
    /// Everything recorded about one heap and what is in it.
    Heap(HeapId),
    /// What is recorded about the team itself, its members, and its heaps as wholes (created, renamed, archived,
    /// context changed), but not what happens inside the heaps, which [`AuditScope::Heap`] reads.
    Team(TeamId),
    /// Everything recorded about one entity in any heap of the given teams, each team's entries limited to the actions
    /// listed with it, so an item's history follows it when it moves to another heap, of its team or another
    /// (architecture.md, Data model, Audit log). Entries recorded outside the heaps, such as a membership's, are left
    /// out, as they are from [`AuditScope::Heap`]. The query's own `actions` still apply to every team.
    Entity {
        entity_id: Uuid,
        teams: &'a [(TeamId, Vec<AuditAction>)],
    },
    /// Everything recorded about several heaps and what is in them, as [`AuditScope::Heap`] reads one. The heaps come
    /// in groups, a team's each, with the actions to read for that group. The query's own `actions` still apply to
    /// every group.
    Heaps(&'a [(Vec<HeapId>, Vec<AuditAction>)]),
}

/// Position after which a page of audit entries starts: the last entry of the previous page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditCursor {
    pub created_at: Timestamp,
    pub id: Uuid,
}

/// What to read from the log: newest first, `limit` entries of `actions` in `scope` after `after`, about
/// `entity_id` only when it is given.
#[derive(Clone, Copy, Debug)]
pub struct AuditQuery<'a> {
    pub scope: AuditScope<'a>,
    pub entity_id: Option<Uuid>,
    /// Only entries of these actions. Empty reads nothing.
    pub actions: &'a [AuditAction],
    pub after: Option<AuditCursor>,
    pub limit: u64,
}

/// The entries `query` asks for, newest first; entries made in the same millisecond come in reverse order of their
/// IDs, which is the reverse order they were made in.
///
/// [`AuditScope::Heaps`] is read in one query per [`IN_LIST_CHUNK`] heaps, each with the same filters, order, cursor
/// and `limit`, and the rows merged in that order. Groups with the same actions are joined first, so their action
/// lists don't add up in the bound parameters.
pub async fn list_audit_entries(
    db: &impl ConnectionTrait,
    query: AuditQuery<'_>,
) -> Result<Vec<AuditEntry>, StoreError> {
    if query.actions.is_empty() {
        return Ok(Vec::new());
    }
    let scope = match query.scope {
        AuditScope::Heaps(groups) => return list_heaps_entries(db, &query, groups).await,
        AuditScope::Heap(heap_id) => Condition::all().add(audit_log::Column::HeapId.eq(id_to_db(heap_id.as_uuid()))),
        AuditScope::Team(team_id) => Condition::all()
            .add(audit_log::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
            .add(
                Condition::any()
                    .add(audit_log::Column::HeapId.is_null())
                    .add(audit_log::Column::EntityType.eq(EntityType::Heap.code())),
            ),
        AuditScope::Entity { entity_id, teams } => Condition::all()
            .add(audit_log::Column::HeapId.is_not_null())
            .add(audit_log::Column::EntityId.eq(id_to_db(&entity_id)))
            .add(teams.iter().fold(Condition::any(), |any, (team_id, actions)| {
                any.add(
                    Condition::all()
                        .add(audit_log::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
                        .add(audit_log::Column::Action.is_in(actions.iter().map(|action| action.code()))),
                )
            })),
    };
    read_entries(db, &query, scope).await
}

/// The entries of `query` in the heaps of `groups`, as [`list_audit_entries`] reads them.
async fn list_heaps_entries(
    db: &impl ConnectionTrait,
    query: &AuditQuery<'_>,
    groups: &[(Vec<HeapId>, Vec<AuditAction>)],
) -> Result<Vec<AuditEntry>, StoreError> {
    // Groups come a team's each, but their actions are a role's, so joining them leaves a group or two.
    let mut joined: Vec<(Vec<HeapId>, &[AuditAction])> = Vec::new();
    for (heaps, actions) in groups {
        match joined.iter_mut().find(|(_, joined)| *joined == actions.as_slice()) {
            Some((joined, _)) => joined.extend_from_slice(heaps),
            None => joined.push((heaps.clone(), actions)),
        }
    }
    let mut entries = Vec::new();
    for (heaps, actions) in &joined {
        for chunk in heaps.chunks(IN_LIST_CHUNK) {
            let scope = Condition::all()
                .add(audit_log::Column::HeapId.is_in(chunk.iter().map(|heap| id_to_db(heap.as_uuid()))))
                .add(audit_log::Column::Action.is_in(actions.iter().map(|action| action.code())));
            entries.extend(read_entries(db, query, scope).await?);
        }
    }
    entries.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
    entries.truncate(usize::try_from(query.limit).unwrap_or(usize::MAX));
    Ok(entries)
}

/// The entries of `query` within `scope`, which stands in for `query.scope`.
async fn read_entries(
    db: &impl ConnectionTrait,
    query: &AuditQuery<'_>,
    scope: Condition,
) -> Result<Vec<AuditEntry>, StoreError> {
    let mut select = audit_log::Entity::find()
        .filter(audit_log::Column::Action.is_in(query.actions.iter().map(|action| action.code())))
        .filter(scope);
    if let Some(entity_id) = query.entity_id {
        select = select.filter(audit_log::Column::EntityId.eq(id_to_db(&entity_id)));
    }
    if let Some(cursor) = query.after {
        let created_at = cursor.created_at.as_millis();
        select = select.filter(
            Condition::any().add(audit_log::Column::CreatedAt.lt(created_at)).add(
                Condition::all()
                    .add(audit_log::Column::CreatedAt.eq(created_at))
                    .add(audit_log::Column::Id.lt(id_to_db(&cursor.id))),
            ),
        );
    }
    select
        .order_by_desc(audit_log::Column::CreatedAt)
        .order_by_desc(audit_log::Column::Id)
        .limit(query.limit)
        .all(db)
        .await?
        .into_iter()
        .map(to_entry)
        .collect()
}

/// The time of the newest entry about `entity_id`, or `None` when there is none.
pub async fn find_latest_entry_time(
    db: &impl ConnectionTrait,
    entity_id: Uuid,
) -> Result<Option<Timestamp>, StoreError> {
    let row = audit_log::Entity::find()
        .filter(audit_log::Column::EntityId.eq(id_to_db(&entity_id)))
        .order_by_desc(audit_log::Column::CreatedAt)
        .order_by_desc(audit_log::Column::Id)
        .one(db)
        .await?;
    row.map(|row| {
        RowReader {
            table: TABLE,
            id: &row.id,
        }
        .timestamp(row.created_at)
    })
    .transpose()
}

/// The entries about `entity_id` made after `after`, by anyone, newest first, as a locking read
/// (`FOR SHARE` on MySQL and Postgres): a plain read on MySQL would see the snapshot fixed by the transaction's first
/// read, not what committed while it waited for a lock.
pub async fn list_entries_after_locking(
    db: &impl ConnectionTrait,
    entity_id: Uuid,
    after: Timestamp,
) -> Result<Vec<AuditEntry>, StoreError> {
    let query = audit_log::Entity::find()
        .filter(audit_log::Column::EntityId.eq(id_to_db(&entity_id)))
        .filter(audit_log::Column::CreatedAt.gt(after.as_millis()))
        .order_by_desc(audit_log::Column::CreatedAt)
        .order_by_desc(audit_log::Column::Id);
    crate::items::shared_if(query, true)
        .all(db)
        .await?
        .into_iter()
        .map(to_entry)
        .collect()
}

/// The title each of `item_ids` had when it left `team_id`, from the `item_title` its latest `item_moved` entry in that
/// team recorded. An item that never left the team, or left before the entry recorded it, is absent.
///
/// Items are never deleted and a move is the only way out of a team, so the latest `item_moved` entry of an item that
/// is no longer in the team is the one that took it out. Size assumption: a page of the log names a handful of such
/// items, each moved out a few times.
pub async fn list_left_item_titles(
    db: &impl ConnectionTrait,
    team_id: TeamId,
    item_ids: &[ItemId],
) -> Result<HashMap<ItemId, String>, StoreError> {
    if item_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = audit_log::Entity::find()
        .filter(audit_log::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
        .filter(audit_log::Column::Action.eq(AuditAction::ItemMoved.code()))
        .filter(audit_log::Column::EntityId.is_in(item_ids.iter().map(|id| id_to_db(id.as_uuid()))))
        .order_by_desc(audit_log::Column::CreatedAt)
        .order_by_desc(audit_log::Column::Id)
        .all(db)
        .await?;
    let mut titles = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for entry in rows.into_iter().map(to_entry) {
        let entry = entry?;
        let item_id = ItemId::from_uuid(entry.entity_id);
        // Only the latest entry of an item counts, whether or not it has a title.
        if !seen.insert(item_id) {
            continue;
        }
        if let Some(title) = entry
            .diff
            .get(AuditField::ItemTitle.code())
            .and_then(serde_json::Value::as_str)
        {
            titles.insert(item_id, title.to_owned());
        }
    }
    Ok(titles)
}

/// How many people joined the team through each of `link_ids`, ever, from the `member_joined` entries recorded against
/// the link. People who have since left still count. A link nobody joined through is absent from the map.
///
/// Callers pass the ids of one team's links, so the query needs no team filter and the entity index serves it.
pub async fn count_joins_by_invite_link(
    db: &impl ConnectionTrait,
    link_ids: &[InviteLinkId],
) -> Result<HashMap<InviteLinkId, u32>, StoreError> {
    if link_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, i64)> = audit_log::Entity::find()
        .select_only()
        .column(audit_log::Column::EntityId)
        .column_as(Expr::col(audit_log::Column::Id).count(), "joins")
        .filter(audit_log::Column::EntityType.eq(EntityType::InviteLink.code()))
        .filter(audit_log::Column::Action.eq(AuditAction::MemberJoined.code()))
        .filter(audit_log::Column::EntityId.is_in(link_ids.iter().map(|id| id_to_db(id.as_uuid()))))
        .group_by(audit_log::Column::EntityId)
        .into_tuple()
        .all(db)
        .await?;
    rows.into_iter()
        .map(|(entity_id, joins)| {
            let read = RowReader {
                table: TABLE,
                id: &entity_id,
            };
            let id = InviteLinkId::from_uuid(read.uuid(&entity_id)?);
            let joins = u32::try_from(joins).map_err(|_| read.corrupt(format!("join count {joins} out of range")))?;
            Ok((id, joins))
        })
        .collect()
}

/// Actions that name a member as the actor without being their own act in the team, so they don't show that the
/// member acted there.
const NOT_OWN_ACT_IN_TEAM: &[AuditAction] = &[
    // A display-name change is written into every team the user belongs to, so it says nothing about this one.
    AuditAction::UserUpdated,
    // A role change is an admin's act, and the operator's promotion of a member is recorded with the member as the
    // actor, since an entry needs an account and the operator has none.
    AuditAction::MemberRoleChanged,
    // Leaving and lifting a block are written by someone who is out of the team, or about to be, so an entry of a
    // past membership at the same instant as a re-add can't count for the new one.
    AuditAction::MemberLeft,
    AuditAction::TeamAddBlockLifted,
];

/// The time of each of `actors`' newest entry in the team's audit log that is their own act in the team (not one of
/// [`NOT_OWN_ACT_IN_TEAM`]), to tell whether a member has acted in the team since they joined. An actor with no such
/// entry is absent from the map. One grouped query per [`IN_LIST_CHUNK`] actors, served by the
/// `(team_id, actor_user_id, created_at)` index.
pub async fn find_latest_entry_times_by_actor(
    db: &impl ConnectionTrait,
    team_id: TeamId,
    actors: &[UserId],
) -> Result<HashMap<UserId, Timestamp>, StoreError> {
    let mut latest = HashMap::new();
    for chunk in actors.chunks(IN_LIST_CHUNK) {
        let rows: Vec<(String, i64)> = audit_log::Entity::find()
            .select_only()
            .column(audit_log::Column::ActorUserId)
            .column_as(Expr::col(audit_log::Column::CreatedAt).max(), "latest")
            .filter(audit_log::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
            .filter(audit_log::Column::ActorUserId.is_in(chunk.iter().map(|id| id_to_db(id.as_uuid()))))
            .filter(audit_log::Column::Action.is_not_in(NOT_OWN_ACT_IN_TEAM.iter().map(|action| action.code())))
            .group_by(audit_log::Column::ActorUserId)
            .into_tuple()
            .all(db)
            .await?;
        for (actor, created_at) in rows {
            let read = RowReader {
                table: TABLE,
                id: &actor,
            };
            latest.insert(UserId::from_uuid(read.uuid(&actor)?), read.timestamp(created_at)?);
        }
    }
    Ok(latest)
}

fn to_entry(row: audit_log::Model) -> Result<AuditEntry, StoreError> {
    let read = RowReader {
        table: TABLE,
        id: &row.id,
    };
    let action =
        AuditAction::from_code(&row.action).ok_or_else(|| read.corrupt(format!("unknown action {:?}", row.action)))?;
    let entity_type = EntityType::from_code(&row.entity_type)
        .ok_or_else(|| read.corrupt(format!("unknown entity type {:?}", row.entity_type)))?;
    let diff = serde_json::from_str(&row.diff).map_err(|e| read.corrupt(format!("diff is not JSON: {e}")))?;
    Ok(AuditEntry {
        id: read.uuid(&row.id)?,
        team_id: TeamId::from_uuid(read.uuid(&row.team_id)?),
        heap_id: row
            .heap_id
            .as_deref()
            .map(|h| read.uuid(h).map(HeapId::from_uuid))
            .transpose()?,
        actor: UserId::from_uuid(read.uuid(&row.actor_user_id)?),
        action,
        entity_type,
        entity_id: read.uuid(&row.entity_id)?,
        diff,
        run_id: row
            .run_id
            .as_deref()
            .map(|run| read.uuid(run).map(RunId::from_uuid))
            .transpose()?,
        source: row
            .source
            .as_deref()
            .map(|source| {
                AuditSource::from_code(source).ok_or_else(|| read.corrupt(format!("unknown source {source:?}")))
            })
            .transpose()?,
        created_at: read.timestamp(row.created_at)?,
    })
}
