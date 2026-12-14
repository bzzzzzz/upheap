//! The items whose Jira issues are to be brought up to date: one row per item, made or touched when the item
//! changes in a linked heap, or moves out of one into a heap that isn't linked (which the row says, for the last
//! comment on its issue).

use std::collections::{HashMap, HashSet};

use domain::audit::EntityType;
use domain::item::StateKind;
use domain::{HeapId, ItemId, TagId, TeamId, Timestamp};
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait, ExprTrait, JoinType, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect,
};
use uuid::Uuid;

use crate::StoreError;
use crate::audit::NewAuditEntry;
use crate::codes::{IN_LIST_CHUNK, RowReader, id_to_db};
use crate::entities::{heaps, item_tags, items, jira_heap_links, jira_issue_links, jira_outbox};

const TABLE: &str = "jira_outbox";

/// An item waiting to be pushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub item_id: ItemId,
    /// When the item last changed.
    pub changed_at: Timestamp,
    /// How many pushes of it failed since it last changed.
    pub attempts: u32,
    /// The linked heap the item moved out of since its last push, whose issue gets the last comment.
    pub moved_out_of: Option<HeapId>,
}

/// How a mark queues its rows. Ordinary rows are pushed first; a bulk mark leaves an existing row's flag as it was, so
/// a pending ordinary change isn't sent to the back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Ordinary,
    Bulk,
}

/// Marks every item that `entries` are about and that is in a linked heap: each gets a row with `changed_at` the
/// entry's time and no failed attempts.
///
/// It lives here, and [`crate::audit::insert_audit_entry`] and [`crate::audit::insert_audit_entries`] call it, because
/// every item change writes an item audit entry in its transaction. A use case can't forget the mark, and a change
/// that is rolled back is never sent. Without an item entry in a heap, nothing is queried.
pub(crate) async fn mark_for_entries(db: &impl ConnectionTrait, entries: &[NewAuditEntry]) -> Result<(), StoreError> {
    let items: Vec<(HeapId, Uuid, Timestamp)> = entries
        .iter()
        .filter(|entry| entry.entity_type == EntityType::Item)
        .filter_map(|entry| Some((entry.heap_id?, entry.entity_id, entry.created_at)))
        .collect();
    if items.is_empty() {
        return Ok(());
    }
    let heap_ids: Vec<HeapId> = items
        .iter()
        .map(|(heap, _, _)| *heap)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let linked = linked_heaps(db, &heap_ids).await?;
    // One row per item: a statement can't change a row twice (Postgres refuses), and the latest entry wins.
    let mut latest: HashMap<Uuid, Timestamp> = HashMap::new();
    for (heap, item, at) in items {
        if linked.contains(&heap) {
            let entry = latest.entry(item).or_insert(at);
            *entry = (*entry).max(at);
        }
    }
    let rows: Vec<jira_outbox::ActiveModel> = latest
        .into_iter()
        .map(|(item, at)| jira_outbox::ActiveModel {
            item_id: Set(id_to_db(&item)),
            changed_at: Set(at.as_millis()),
            attempts: Set(0),
            moved_out_of: Set(None),
            bulk: Set(false),
        })
        .collect();
    upsert_rows(db, rows, Mark::Ordinary).await
}

/// Marks `item_ids` as changed at `at`, with no failed attempts.
pub async fn mark_items(
    db: &impl ConnectionTrait,
    item_ids: &[ItemId],
    at: Timestamp,
    mark: Mark,
) -> Result<(), StoreError> {
    let rows = item_ids
        .iter()
        .map(|item| jira_outbox::ActiveModel {
            item_id: Set(id_to_db(item.as_uuid())),
            changed_at: Set(at.as_millis()),
            attempts: Set(0),
            moved_out_of: Set(None),
            bulk: Set(mark == Mark::Bulk),
        })
        .collect();
    upsert_rows(db, rows, mark).await
}

/// Marks every item that carries `tag_id` (an active link, whatever the item's state) and is in a linked heap, as
/// changed at `at`, with no failed attempts.
///
/// A tag's name is a label on the issues of its items, but a rename writes an entry about the tag, not about them, so
/// [`mark_for_entries`] doesn't see it: the rename calls this in its transaction instead.
pub async fn mark_tag_items(db: &impl ConnectionTrait, tag_id: TagId, at: Timestamp) -> Result<(), StoreError> {
    let rows: Vec<(String, String)> = item_tags::Entity::find()
        .select_only()
        .column(item_tags::Column::ItemId)
        .column(items::Column::HeapId)
        .join(
            JoinType::InnerJoin,
            item_tags::Entity::belongs_to(items::Entity)
                .from(item_tags::Column::ItemId)
                .to(items::Column::Id)
                .into(),
        )
        .filter(item_tags::Column::TagId.eq(id_to_db(tag_id.as_uuid())))
        .filter(item_tags::Column::RemovedAt.is_null())
        .into_tuple()
        .all(db)
        .await?;
    let mut carried: Vec<(HeapId, ItemId)> = Vec::with_capacity(rows.len());
    for (item, heap) in rows {
        let read = RowReader {
            table: "item_tags",
            id: &item,
        };
        carried.push((
            HeapId::from_uuid(read.uuid(&heap)?),
            ItemId::from_uuid(read.uuid(&item)?),
        ));
    }
    if carried.is_empty() {
        return Ok(());
    }
    let heap_ids: Vec<HeapId> = carried
        .iter()
        .map(|(heap, _)| *heap)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let linked = linked_heaps(db, &heap_ids).await?;
    let item_ids: Vec<ItemId> = carried
        .into_iter()
        .filter(|(heap, _)| linked.contains(heap))
        .map(|(_, item)| item)
        .collect();
    mark_items(db, &item_ids, at, Mark::Bulk).await
}

/// Marks the items of those of `heap_ids` that are linked, as changed at `at`, with no failed attempts: every item
/// that has an issue, whatever its state, and every open one.
///
/// Each issue's description links to its item by the team's and the heap's slugs, but a slug change writes an entry
/// about the heap or the team, not about the items, so [`mark_for_entries`] doesn't see it: the heap's slug change
/// calls this in its transaction instead, holding the heap's lock. Open items are marked even with no issue seen,
/// since a push that read the old slugs may be making their issue right now; marking them again makes the push keep
/// the row and send the new link. A closed item with no issue is never made in Jira, so it is left alone.
pub async fn mark_heap_items(db: &impl ConnectionTrait, heap_ids: &[HeapId], at: Timestamp) -> Result<(), StoreError> {
    let linked = linked_heaps(db, heap_ids).await?;
    mark_issue_or_open_items(db, &linked, at).await
}

/// Marks every item that has an issue, and every open one, in the team's linked heaps, as [`mark_heap_items`] does
/// for a heap: the team's slug change calls this in its transaction.
///
/// A plain read of the links, where [`linked_heaps`] locks them: the rename holds the team's row, which a link or an
/// unlink needs for its audit entry after it wrote its link row, so a locking read here could deadlock with it. The
/// plain read is current enough, since the snapshot is taken after the team's row was locked, and a link or unlink
/// that changes whether a heap is linked writes an audit entry, so it committed before or waits until after.
pub async fn mark_team_items(db: &impl ConnectionTrait, team_id: TeamId, at: Timestamp) -> Result<(), StoreError> {
    let found: Vec<String> = jira_heap_links::Entity::find()
        .select_only()
        .column(jira_heap_links::Column::HeapId)
        .join(
            JoinType::InnerJoin,
            jira_heap_links::Entity::belongs_to(heaps::Entity)
                .from(jira_heap_links::Column::HeapId)
                .to(heaps::Column::Id)
                .into(),
        )
        .filter(heaps::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
        .filter(jira_heap_links::Column::UnlinkedAt.is_null())
        .into_tuple()
        .all(db)
        .await?;
    let mut linked = Vec::with_capacity(found.len());
    for id in found {
        let read = RowReader {
            table: "jira_heap_links",
            id: &id,
        };
        linked.push(HeapId::from_uuid(read.uuid(&id)?));
    }
    mark_issue_or_open_items(db, &linked, at).await
}

/// Marks the items of `heaps` that have an issue or are open. The IDs are read into memory, which assumes a team's
/// linked heaps hold thousands of such items, not millions.
async fn mark_issue_or_open_items(
    db: &impl ConnectionTrait,
    heaps: &[HeapId],
    at: Timestamp,
) -> Result<(), StoreError> {
    let mut item_ids = Vec::new();
    for chunk in heaps.chunks(IN_LIST_CHUNK) {
        let found: Vec<String> = items::Entity::find()
            .select_only()
            .column(items::Column::Id)
            .join(
                JoinType::LeftJoin,
                items::Entity::belongs_to(jira_issue_links::Entity)
                    .from(items::Column::Id)
                    .to(jira_issue_links::Column::ItemId)
                    .into(),
            )
            .filter(items::Column::HeapId.is_in(chunk.iter().map(|id| id_to_db(id.as_uuid()))))
            .filter(
                Condition::any()
                    .add(jira_issue_links::Column::ItemId.is_not_null())
                    .add(items::Column::State.is_in(StateKind::OPEN.iter().map(|state| state.code()))),
            )
            .into_tuple()
            .all(db)
            .await?;
        for id in found {
            let read = RowReader {
                table: "items",
                id: &id,
            };
            item_ids.push(ItemId::from_uuid(read.uuid(&id)?));
        }
    }
    mark_items(db, &item_ids, at, Mark::Bulk).await
}

/// Marks `item_id` as changed at `at`, with no failed attempts, and as having moved out of the linked heap
/// `from_heap`. Any other mark of the item clears it.
pub async fn mark_moved_out(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    from_heap: HeapId,
    at: Timestamp,
) -> Result<(), StoreError> {
    let row = jira_outbox::ActiveModel {
        item_id: Set(id_to_db(item_id.as_uuid())),
        changed_at: Set(at.as_millis()),
        attempts: Set(0),
        moved_out_of: Set(Some(id_to_db(from_heap.as_uuid()))),
        bulk: Set(false),
    };
    upsert_rows(db, vec![row], Mark::Ordinary).await
}

async fn upsert_rows(
    db: &impl ConnectionTrait,
    rows: Vec<jira_outbox::ActiveModel>,
    mark: Mark,
) -> Result<(), StoreError> {
    // Well under the bind-parameter limits of SQLite and MySQL at 5 columns a row.
    const CHUNK: usize = 500;
    let mut on_conflict = OnConflict::column(jira_outbox::Column::ItemId);
    on_conflict.update_columns([
        jira_outbox::Column::ChangedAt,
        jira_outbox::Column::Attempts,
        jira_outbox::Column::MovedOutOf,
    ]);
    if mark == Mark::Ordinary {
        on_conflict.update_column(jira_outbox::Column::Bulk);
    }
    for chunk in rows.chunks(CHUNK) {
        jira_outbox::Entity::insert_many(chunk.iter().cloned())
            .on_conflict(on_conflict.clone())
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

/// Those of `heap_ids` that have a link that isn't unlinked.
///
/// A locking read (`FOR SHARE`), though it changes nothing: on MySQL a plain read in a `REPEATABLE READ` transaction
/// sees the snapshot of the transaction's first read, which an item write makes before it locks the heap, so a link
/// committed meanwhile would be missed and the item never marked. A locking read sees the latest committed row. It
/// costs nothing on Postgres, and SQLite has no row locks and drops the clause.
async fn linked_heaps(db: &impl ConnectionTrait, heap_ids: &[HeapId]) -> Result<Vec<HeapId>, StoreError> {
    let mut linked = Vec::new();
    for chunk in heap_ids.chunks(IN_LIST_CHUNK) {
        let found: Vec<String> = jira_heap_links::Entity::find()
            .select_only()
            .column(jira_heap_links::Column::HeapId)
            .filter(jira_heap_links::Column::HeapId.is_in(chunk.iter().map(|id| id_to_db(id.as_uuid()))))
            .filter(jira_heap_links::Column::UnlinkedAt.is_null())
            .lock_shared()
            .into_tuple()
            .all(db)
            .await?;
        for id in found {
            let read = RowReader {
                table: "jira_heap_links",
                id: &id,
            };
            linked.push(HeapId::from_uuid(read.uuid(&id)?));
        }
    }
    Ok(linked)
}

/// The IDs of the items in `heaps`, as a subquery.
fn in_heaps(heaps: &[HeapId]) -> sea_orm::sea_query::SelectStatement {
    sea_orm::sea_query::Query::select()
        .column(items::Column::Id)
        .from(items::Entity)
        .and_where(items::Column::HeapId.is_in(heaps.iter().map(|id| id_to_db(id.as_uuid()))))
        .to_owned()
}

/// Up to `limit` rows with fewer than `max_attempts` failed attempts, ordinary rows before bulk ones (see [`Mark`]),
/// each the oldest change first, leaving out the rows of items in `held_heaps` so that a heap whose rows can't be
/// pushed doesn't take the place of the others'. The list of held heaps is as long as the links are many, which is few
/// (one owner), so it goes in one `IN` list.
pub async fn list_pending(
    db: &impl ConnectionTrait,
    max_attempts: u32,
    limit: u64,
    held_heaps: &[HeapId],
) -> Result<Vec<OutboxRow>, StoreError> {
    let mut query = jira_outbox::Entity::find().filter(jira_outbox::Column::Attempts.lt(attempts_bound(max_attempts)));
    if !held_heaps.is_empty() {
        query = query.filter(jira_outbox::Column::ItemId.not_in_subquery(in_heaps(held_heaps)));
    }
    let rows = query
        .order_by_asc(jira_outbox::Column::Bulk)
        .order_by_asc(jira_outbox::Column::ChangedAt)
        .order_by_asc(jira_outbox::Column::ItemId)
        .limit(limit)
        .all(db)
        .await?;
    rows.into_iter()
        .map(|row| {
            let read = RowReader {
                table: TABLE,
                id: &row.item_id,
            };
            Ok(OutboxRow {
                item_id: ItemId::from_uuid(read.uuid(&row.item_id)?),
                changed_at: read.timestamp(row.changed_at)?,
                attempts: u32::try_from(row.attempts).map_err(|_| read.corrupt("negative attempts".to_owned()))?,
                moved_out_of: row
                    .moved_out_of
                    .as_deref()
                    .map(|id| read.uuid(id).map(HeapId::from_uuid))
                    .transpose()?,
            })
        })
        .collect()
}

/// How many rows with fewer than `max_attempts` failed attempts are of items in `heaps`.
pub async fn count_pending_in_heaps(
    db: &impl ConnectionTrait,
    max_attempts: u32,
    heaps: &[HeapId],
) -> Result<u64, StoreError> {
    if heaps.is_empty() {
        return Ok(0);
    }
    Ok(jira_outbox::Entity::find()
        .filter(jira_outbox::Column::Attempts.lt(attempts_bound(max_attempts)))
        .filter(jira_outbox::Column::ItemId.in_subquery(in_heaps(heaps)))
        .count(db)
        .await?)
}

/// Whether any row of an item in `heap_id` has failed attempts: something is stuck there.
pub async fn has_failing_rows_in_heap(db: &impl ConnectionTrait, heap_id: HeapId) -> Result<bool, StoreError> {
    Ok(jira_outbox::Entity::find()
        .filter(jira_outbox::Column::Attempts.gt(0))
        .filter(jira_outbox::Column::ItemId.in_subquery(in_heaps(&[heap_id])))
        .count(db)
        .await?
        > 0)
}

fn attempts_bound(max_attempts: u32) -> i32 {
    i32::try_from(max_attempts).unwrap_or(i32::MAX)
}

/// Deletes the row of `item_id` only if it still says `changed_at`: a row that changed meanwhile stays.
pub async fn delete_if_unchanged(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    changed_at: Timestamp,
) -> Result<(), StoreError> {
    jira_outbox::Entity::delete_many()
        .filter(jira_outbox::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .filter(jira_outbox::Column::ChangedAt.eq(changed_at.as_millis()))
        .exec(db)
        .await?;
    Ok(())
}

/// Counts one more failed attempt on the row of `item_id`.
pub async fn record_attempt(db: &impl ConnectionTrait, item_id: ItemId) -> Result<(), StoreError> {
    jira_outbox::Entity::update_many()
        .col_expr(
            jira_outbox::Column::Attempts,
            Expr::col(jira_outbox::Column::Attempts).add(1),
        )
        .filter(jira_outbox::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}
