//! A heap's link to a Jira epic, and the Jira issue each item became. A heap has at most one link row. Nothing here is
//! deleted: unlinking sets `unlinked_at`, and linking again revives the row, and an issue link stays keyed by its
//! item, so linking a heap again, to any epic, reuses the issues instead of making duplicates. Every lookup of a
//! heap's link treats an unlinked row as no link.

use std::collections::{BTreeMap, HashMap};

use domain::item::Need;
use domain::{HeapId, ItemId, Timestamp, UserId};
use sea_orm::sea_query::Expr;
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait,
};

use crate::StoreError;
use crate::codes::{IN_LIST_CHUNK, RowReader, id_to_db};
use crate::entities::{items, jira_heap_links, jira_issue_links};

const HEAP_LINKS: &str = "jira_heap_links";

/// A heap's link to an epic, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeapLink {
    pub heap_id: HeapId,
    /// The person who linked it.
    pub linked_by: UserId,
    pub epic_key: String,
    pub epic_id: String,
    pub project_id: String,
    /// The name of the issue type new child issues get.
    pub issue_type: String,
    /// The priority names that replace the defaults, by need; empty for the defaults.
    pub priority_map: BTreeMap<Need, String>,
    /// The IANA name of the time zone the dates are written in; `None` for UTC.
    pub time_zone: Option<String>,
    /// When a push last finished with an item pushed and no error. `None` before the first.
    pub last_pass_at: Option<Timestamp>,
    /// What the last push that touched the link got wrong; `None` after one that went well.
    pub last_error: Option<String>,
    /// How far the polls of the epic got: Jira changes before it, less the polls' overlap, are read. `None` before
    /// the first poll.
    pub polled_at: Option<Timestamp>,
    /// When a poll that did something last started on the link, whatever came of it; `None` before the first.
    pub poll_tried_at: Option<Timestamp>,
    /// When the link was made.
    pub created_at: Timestamp,
}

/// What a link is made from.
#[derive(Clone, Debug)]
pub struct NewHeapLink<'a> {
    pub heap_id: HeapId,
    pub linked_by: UserId,
    pub epic_key: &'a str,
    pub epic_id: &'a str,
    pub project_id: &'a str,
    pub issue_type: &'a str,
    pub priority_map: &'a BTreeMap<Need, String>,
    pub time_zone: Option<&'a str>,
}

fn to_link(row: jira_heap_links::Model) -> Result<HeapLink, StoreError> {
    let read = RowReader {
        table: HEAP_LINKS,
        id: &row.heap_id,
    };
    let priority_map = match row.priority_map.as_deref() {
        None => BTreeMap::new(),
        Some(text) => serde_json::from_str::<BTreeMap<String, String>>(text)
            .map_err(|e| read.corrupt(format!("priority_map is not a JSON object: {e}")))?
            .into_iter()
            .map(|(code, name)| {
                Need::from_code(&code)
                    .map(|need| (need, name))
                    .ok_or_else(|| read.corrupt(format!("unknown need {code:?} in priority_map")))
            })
            .collect::<Result<_, _>>()?,
    };
    Ok(HeapLink {
        priority_map,
        time_zone: row.time_zone,
        heap_id: HeapId::from_uuid(read.uuid(&row.heap_id)?),
        linked_by: UserId::from_uuid(read.uuid(&row.linked_by)?),
        last_pass_at: read.optional_timestamp(row.last_pass_at)?,
        polled_at: read.optional_timestamp(row.polled_at)?,
        poll_tried_at: read.optional_timestamp(row.poll_tried_at)?,
        created_at: read.timestamp(row.created_at)?,
        epic_key: row.epic_key,
        epic_id: row.epic_id,
        project_id: row.project_id,
        issue_type: row.issue_type,
        last_error: row.last_error,
    })
}

/// The link of `heap_id`, if it has one that isn't unlinked.
pub async fn find_heap_link(db: &impl ConnectionTrait, heap_id: HeapId) -> Result<Option<HeapLink>, StoreError> {
    jira_heap_links::Entity::find_by_id(id_to_db(heap_id.as_uuid()))
        .filter(jira_heap_links::Column::UnlinkedAt.is_null())
        .one(db)
        .await?
        .map(to_link)
        .transpose()
}

/// Every link that isn't unlinked, in heap order. One per linked heap, and the owner of the sync is one person, so
/// the list is short; a server with thousands of linked heaps would read them in pages.
pub async fn list_all_heap_links(db: &impl ConnectionTrait) -> Result<Vec<HeapLink>, StoreError> {
    jira_heap_links::Entity::find()
        .filter(jira_heap_links::Column::UnlinkedAt.is_null())
        .order_by_asc(jira_heap_links::Column::HeapId)
        .all(db)
        .await?
        .into_iter()
        .map(to_link)
        .collect()
}

/// The links of those of `heap_ids` that have one, in one query per [`IN_LIST_CHUNK`] heaps.
pub async fn list_heap_links(
    db: &impl ConnectionTrait,
    heap_ids: &[HeapId],
) -> Result<HashMap<HeapId, HeapLink>, StoreError> {
    let mut found = HashMap::new();
    for chunk in heap_ids.chunks(IN_LIST_CHUNK) {
        let rows = jira_heap_links::Entity::find()
            .filter(jira_heap_links::Column::HeapId.is_in(chunk.iter().map(|id| id_to_db(id.as_uuid()))))
            .filter(jira_heap_links::Column::UnlinkedAt.is_null())
            .all(db)
            .await?;
        for row in rows {
            let link = to_link(row)?;
            found.insert(link.heap_id, link);
        }
    }
    Ok(found)
}

/// The map as stored: a JSON object from need code to name, `None` for no overrides.
fn priority_map_text(map: &BTreeMap<Need, String>) -> Option<String> {
    (!map.is_empty()).then(|| {
        let by_code: BTreeMap<&str, &String> = map.iter().map(|(need, name)| (need.code(), name)).collect();
        serde_json::json!(by_code).to_string()
    })
}

/// Links the heap to the epic, replacing the epic, the issue type, the priority map, the time zone and the person of the link it has, reviving the
/// row if it was unlinked, and clears its last error.
pub async fn upsert_heap_link(
    db: &impl ConnectionTrait,
    link: &NewHeapLink<'_>,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = jira_heap_links::ActiveModel {
        heap_id: Set(id_to_db(link.heap_id.as_uuid())),
        linked_by: Set(id_to_db(link.linked_by.as_uuid())),
        epic_key: Set(link.epic_key.to_owned()),
        epic_id: Set(link.epic_id.to_owned()),
        project_id: Set(link.project_id.to_owned()),
        issue_type: Set(link.issue_type.to_owned()),
        priority_map: Set(priority_map_text(link.priority_map)),
        time_zone: Set(link.time_zone.map(str::to_owned)),
        last_pass_at: Set(None),
        last_error: Set(None),
        unlinked_at: Set(None),
        polled_at: Set(None),
        poll_tried_at: Set(None),
        created_at: Set(now.as_millis()),
        updated_at: Set(now.as_millis()),
    };
    let on_conflict = OnConflict::column(jira_heap_links::Column::HeapId)
        .update_columns([
            jira_heap_links::Column::LinkedBy,
            jira_heap_links::Column::EpicKey,
            jira_heap_links::Column::EpicId,
            jira_heap_links::Column::ProjectId,
            jira_heap_links::Column::IssueType,
            jira_heap_links::Column::PriorityMap,
            jira_heap_links::Column::TimeZone,
            jira_heap_links::Column::LastError,
            jira_heap_links::Column::UnlinkedAt,
            jira_heap_links::Column::UpdatedAt,
        ])
        .to_owned();
    jira_heap_links::Entity::insert(row)
        .on_conflict(on_conflict)
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// Marks the link of `heap_id` unlinked at `now`; the row stays. Returns whether there was a link to unlink.
pub async fn unlink_heap_link(db: &impl ConnectionTrait, heap_id: HeapId, now: Timestamp) -> Result<bool, StoreError> {
    let result = jira_heap_links::Entity::update_many()
        .col_expr(jira_heap_links::Column::UnlinkedAt, now.as_millis().into())
        .col_expr(jira_heap_links::Column::UpdatedAt, now.as_millis().into())
        .filter(jira_heap_links::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .filter(jira_heap_links::Column::UnlinkedAt.is_null())
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Records what the last push got wrong on the link of `heap_id`.
pub async fn record_link_error(db: &impl ConnectionTrait, heap_id: HeapId, error: &str) -> Result<(), StoreError> {
    jira_heap_links::Entity::update_many()
        .col_expr(jira_heap_links::Column::LastError, error.into())
        .filter(jira_heap_links::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Clears the last error of the link of `heap_id`.
pub async fn clear_link_error(db: &impl ConnectionTrait, heap_id: HeapId) -> Result<(), StoreError> {
    jira_heap_links::Entity::update_many()
        .col_expr(jira_heap_links::Column::LastError, Expr::value(Option::<String>::None))
        .filter(jira_heap_links::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records a push that pushed an item on the link of `heap_id` at `now`. Leaves its error to [`clear_link_error`].
pub async fn record_link_pass(db: &impl ConnectionTrait, heap_id: HeapId, now: Timestamp) -> Result<(), StoreError> {
    jira_heap_links::Entity::update_many()
        .col_expr(jira_heap_links::Column::LastPassAt, now.as_millis().into())
        .filter(jira_heap_links::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records that the polls of the link of `heap_id` read every change up to `at`.
pub async fn record_link_poll(db: &impl ConnectionTrait, heap_id: HeapId, at: Timestamp) -> Result<(), StoreError> {
    jira_heap_links::Entity::update_many()
        .col_expr(jira_heap_links::Column::PolledAt, at.as_millis().into())
        .filter(jira_heap_links::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records that a poll of the link of `heap_id` that did something started at `now`.
pub async fn record_link_poll_tried(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    now: Timestamp,
) -> Result<(), StoreError> {
    jira_heap_links::Entity::update_many()
        .col_expr(jira_heap_links::Column::PollTriedAt, now.as_millis().into())
        .filter(jira_heap_links::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// The Jira issue an item became.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueLink {
    pub issue_id: String,
    pub issue_key: String,
    /// SHA-256 in lowercase hex of the Markdown last written as the description: the context, then the section the
    /// sync generates. `None` only for a link made before that section, whose context was empty.
    pub description_hash: Option<String>,
    /// SHA-256 in lowercase hex of the Jira text (the description without the generated section) as Jira returned it
    /// after the sync's last description write. `None` for a link made before it was kept, or when Jira's answer had
    /// no description: an edit in Jira isn't noticed until the next write.
    pub jira_text_hash: Option<String>,
    /// SHA-256 in lowercase hex of the item's context at that write; `None` with `jira_text_hash`.
    pub context_hash: Option<String>,
}

/// The issue `item_id` became, if it did.
pub async fn find_issue_link(db: &impl ConnectionTrait, item_id: ItemId) -> Result<Option<IssueLink>, StoreError> {
    Ok(jira_issue_links::Entity::find_by_id(id_to_db(item_id.as_uuid()))
        .one(db)
        .await?
        .map(|row| IssueLink {
            issue_id: row.issue_id,
            issue_key: row.issue_key,
            description_hash: row.description_hash,
            jira_text_hash: row.jira_text_hash,
            context_hash: row.context_hash,
        }))
}

fn to_item_issue_link(row: jira_issue_links::Model) -> Result<(ItemId, IssueLink), StoreError> {
    let read = RowReader {
        table: "jira_issue_links",
        id: &row.item_id,
    };
    let item_id = ItemId::from_uuid(read.uuid(&row.item_id)?);
    let link = IssueLink {
        issue_id: row.issue_id,
        issue_key: row.issue_key,
        description_hash: row.description_hash,
        jira_text_hash: row.jira_text_hash,
        context_hash: row.context_hash,
    };
    Ok((item_id, link))
}

/// The item whose issue has ID `issue_id`, and its issue link, if the sync made one.
pub async fn find_issue_link_by_issue_id(
    db: &impl ConnectionTrait,
    issue_id: &str,
) -> Result<Option<(ItemId, IssueLink)>, StoreError> {
    jira_issue_links::Entity::find()
        .filter(jira_issue_links::Column::IssueId.eq(issue_id))
        .one(db)
        .await?
        .map(to_item_issue_link)
        .transpose()
}

/// Records that `item_id` became `link`.
pub async fn insert_issue_link(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    link: &IssueLink,
    now: Timestamp,
) -> Result<(), StoreError> {
    jira_issue_links::Entity::insert(jira_issue_links::ActiveModel {
        item_id: Set(id_to_db(item_id.as_uuid())),
        issue_id: Set(link.issue_id.clone()),
        issue_key: Set(link.issue_key.clone()),
        description_hash: Set(link.description_hash.clone()),
        jira_text_hash: Set(link.jira_text_hash.clone()),
        context_hash: Set(link.context_hash.clone()),
        comments_wait: Set(false),
        created_at: Set(now.as_millis()),
        updated_at: Set(now.as_millis()),
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

/// What the sync recorded when it last wrote the description of an issue.
#[derive(Clone, Copy, Debug)]
pub struct DescriptionHashes<'a> {
    /// The hash of the Markdown written.
    pub description: &'a str,
    /// The hash of the Jira text Jira returned after the write.
    pub jira_text: Option<&'a str>,
    /// The hash of the item's context at the write.
    pub context: &'a str,
}

/// Records the hashes of the description last written to the issue of `item_id`.
pub async fn set_description_hashes(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    hashes: DescriptionHashes<'_>,
    now: Timestamp,
) -> Result<(), StoreError> {
    jira_issue_links::Entity::update_many()
        .col_expr(
            jira_issue_links::Column::DescriptionHash,
            Expr::value(hashes.description.to_owned()),
        )
        .col_expr(
            jira_issue_links::Column::JiraTextHash,
            Expr::value(hashes.jira_text.map(str::to_owned)),
        )
        .col_expr(
            jira_issue_links::Column::ContextHash,
            Expr::value(hashes.context.to_owned()),
        )
        .col_expr(jira_issue_links::Column::UpdatedAt, now.as_millis().into())
        .filter(jira_issue_links::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records the Jira text hash and the context hash of the issue of `item_id`, leaving `description_hash` alone.
pub async fn set_text_hashes(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    jira_text: &str,
    context: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    jira_issue_links::Entity::update_many()
        .col_expr(jira_issue_links::Column::JiraTextHash, jira_text.into())
        .col_expr(jira_issue_links::Column::ContextHash, context.into())
        .col_expr(jira_issue_links::Column::UpdatedAt, now.as_millis().into())
        .filter(jira_issue_links::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records that a Jira edit of the issue of `item_id` was seen and is to be overwritten: the Jira text hash it was
/// seen with, and no hash for the description last written, so the description is written on every pass until a
/// write succeeds.
pub async fn set_jira_edit_seen(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    jira_text: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    jira_issue_links::Entity::update_many()
        .col_expr(jira_issue_links::Column::JiraTextHash, jira_text.into())
        .col_expr(
            jira_issue_links::Column::DescriptionHash,
            Expr::value(Option::<String>::None),
        )
        .col_expr(jira_issue_links::Column::UpdatedAt, now.as_millis().into())
        .filter(jira_issue_links::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// Records whether the Jira comments of the issue of `item_id` wait to be copied: its item is held, or a copy failed.
/// It leaves `updated_at` alone: the poll writes the flag each time it reads an issue's comments, and the row's
/// content doesn't change.
pub async fn set_comments_wait(db: &impl ConnectionTrait, item_id: ItemId, wait: bool) -> Result<(), StoreError> {
    jira_issue_links::Entity::update_many()
        .col_expr(jira_issue_links::Column::CommentsWait, wait.into())
        .filter(jira_issue_links::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// The issue links whose comments wait, of the items that are in `heap_id` now, in item order. Few issues wait at
/// once: a held item's comments, or a copy that failed.
pub async fn list_waiting_issue_links(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
) -> Result<Vec<(ItemId, IssueLink)>, StoreError> {
    let in_heap = items::Entity::find()
        .select_only()
        .column(items::Column::Id)
        .filter(items::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
        .into_query();
    jira_issue_links::Entity::find()
        .filter(jira_issue_links::Column::CommentsWait.eq(true))
        .filter(jira_issue_links::Column::ItemId.in_subquery(in_heap))
        .order_by_asc(jira_issue_links::Column::ItemId)
        .all(db)
        .await?
        .into_iter()
        .map(to_item_issue_link)
        .collect()
}
