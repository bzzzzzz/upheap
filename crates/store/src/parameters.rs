//! Custom parameters with their options and tag links. Parameters and options are archived, never deleted, and
//! tag links are marked removed; there is no delete function, on purpose.
//!
//! A parameter is read and written whole: its row, its options and its tag links. A team parameter read for a heap
//! also carries the heap's own links (`heap_parameter_tags`), which are written separately ([`change_heap_links`],
//! [`set_heap_links`]). Every function that returns a parameter returns all three.
//!
//! A parameter is owned by a heap or by a team: exactly one of `heap_id` and `team_id` is set, which reading a row
//! checks. A heap uses a team parameter through a `heap_parameters` row, which holds the heap's weight for it.
//! [`list_parameters`] shows a heap its own parameters and the team parameters it uses as one list, so everything
//! that reads a heap's parameters sees the ones it uses as its own.

use std::collections::{BTreeSet, HashMap};

use domain::parameter::{
    ArchivedOption, OptionLabel, Parameter, ParameterName, ParameterOption, ParameterOwner, Weight,
};
use domain::{HeapId, ItemId, OptionId, ParameterId, TagId, TeamId, Timestamp, Version};
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect, Select,
};

use crate::StoreError;
use crate::codes::{IN_LIST_CHUNK, RowReader, id_to_db, version_to_db};
use crate::entities::{
    heap_parameter_tags, heap_parameters, item_parameter_values, items, parameter_options, parameter_tags, parameters,
};

const TABLE: &str = "parameters";
const USES_TABLE: &str = "heap_parameters";

/// A heap's use of a team parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapUse {
    pub heap_id: HeapId,
    pub parameter_id: ParameterId,
    /// The heap's weight for the parameter.
    pub weight: Weight,
    /// `None` while the heap uses the parameter.
    pub stopped_at: Option<Timestamp>,
}

/// How a read locks the rows it reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lock {
    None,
    /// `FOR SHARE` on MySQL and Postgres: sees the latest committed rows, not the transaction's snapshot.
    Share,
    /// `FOR UPDATE` on the parameter row, `FOR SHARE` on its options and tag links.
    Update,
}

fn locked<E: EntityTrait>(query: Select<E>, lock: Lock) -> Select<E> {
    match lock {
        Lock::None => query,
        Lock::Share => query.lock_shared(),
        Lock::Update => query.lock_exclusive(),
    }
}

/// The lock for a parameter's options and tag links when the parameter row is read with `lock`.
const fn child_lock(lock: Lock) -> Lock {
    match lock {
        Lock::None => Lock::None,
        Lock::Share | Lock::Update => Lock::Share,
    }
}

/// Inserts a new parameter with its options and tag links, ignoring `heap_tags`. The caller has checked the tags
/// belong to its owner.
/// A team parameter's own weight is stored as `0` and never read: each heap's weight is in its use row.
pub async fn insert_parameter(db: &impl ConnectionTrait, parameter: &Parameter) -> Result<(), StoreError> {
    let id = id_to_db(parameter.id.as_uuid());
    let (heap_id, team_id, weight) = match parameter.owner {
        ParameterOwner::Heap(heap) => (Some(id_to_db(heap.as_uuid())), None, i32::from(parameter.weight.get())),
        ParameterOwner::Team(team) => (None, Some(id_to_db(team.as_uuid())), 0),
    };
    let row = parameters::ActiveModel {
        version: Set(version_to_db(parameter.version, TABLE, &id)?),
        id: Set(id),
        heap_id: Set(heap_id),
        team_id: Set(team_id),
        name: Set(parameter.name.as_str().to_owned()),
        weight: Set(weight),
        created_at: Set(parameter.created_at.as_millis()),
        archived_at: Set(parameter.archived_at.map(Timestamp::as_millis)),
    };
    parameters::Entity::insert(row).exec_without_returning(db).await?;
    sync_options(db, parameter).await?;
    sync_tags(db, parameter.id, &parameter.tags, parameter.created_at).await
}

/// The parameter's own row. For a team parameter that is the team's: its weight is `0` and not meaningful, and it is
/// archived only when the team archived it.
pub async fn find_parameter(db: &impl ConnectionTrait, id: ParameterId) -> Result<Option<Parameter>, StoreError> {
    load_one(db, id, Lock::None).await
}

/// Reads the parameter and locks its row until the transaction ends. Its options and tag links are read with a
/// locking read too, so they are the latest committed ones even on MySQL.
///
/// Callers lock the heap first, as every heap write does, so the order of locks is always heap, then parameter.
pub async fn lock_parameter(db: &impl ConnectionTrait, id: ParameterId) -> Result<Option<Parameter>, StoreError> {
    load_one(db, id, Lock::Update).await
}

/// Reads the parameter with a shared lock until the transaction ends, so it can't change under the caller, but other
/// readers aren't held off. For a heap's writes about a team parameter (use, stop, its weight in the heap), which
/// need the parameter not to be archived under them and write nothing to it. An exclusive lock there would deadlock
/// on MySQL with an item write in another heap of the team, which holds gap locks on `heap_parameters` and asks for
/// this row shared. Team parameter writes still lock it exclusively, after every heap of the team.
pub async fn lock_parameter_shared(
    db: &impl ConnectionTrait,
    id: ParameterId,
) -> Result<Option<Parameter>, StoreError> {
    load_one(db, id, Lock::Share).await
}

/// The parameter an option belongs to, or `None` for an unknown option.
pub async fn find_option_parameter(
    db: &impl ConnectionTrait,
    option_id: OptionId,
) -> Result<Option<ParameterId>, StoreError> {
    let Some(row) = parameter_options::Entity::find_by_id(id_to_db(option_id.as_uuid()))
        .one(db)
        .await?
    else {
        return Ok(None);
    };
    let read = RowReader {
        table: "parameter_options",
        id: &row.id,
    };
    Ok(Some(ParameterId::from_uuid(read.uuid(&row.parameter_id)?)))
}

/// Every parameter of `heap_id`, archived ones included, by name ignoring case, then by ID: the heap's own, and the
/// team parameters it has a use row for, as the heap sees them. Of a team parameter, `weight` is the heap's, and
/// `archived_at` is the team's, or else the time the heap stopped using it, so a parameter in use in this heap is
/// exactly one that isn't archived. Never pass one of those to [`update_parameter`]; read it with [`lock_parameter`].
///
/// Sorted here rather than in SQL, because MySQL and SQLite order text differently by default.
pub async fn list_parameters(db: &impl ConnectionTrait, heap_id: HeapId) -> Result<Vec<Parameter>, StoreError> {
    load_heap(db, heap_id, Lock::None).await
}

/// [`list_parameters`] (the same projection) with a locking read, for item writes that check values against the
/// parameters after locking the heap: on MySQL a plain read would see the snapshot from before the lock was granted.
pub async fn list_parameters_locking(db: &impl ConnectionTrait, heap_id: HeapId) -> Result<Vec<Parameter>, StoreError> {
    load_heap(db, heap_id, Lock::Share).await
}

/// [`list_parameters`] for each of `heap_ids`, read per chunk of heap IDs rather than one heap at a time. Every heap
/// asked for has an entry, empty when it has no parameters.
pub async fn list_parameters_of_heaps(
    db: &impl ConnectionTrait,
    heap_ids: &[HeapId],
) -> Result<HashMap<HeapId, Vec<Parameter>>, StoreError> {
    load_heaps(db, heap_ids, Lock::None).await
}

/// Writes `parameter` with its options and tag links if the stored row still has version `expected`, and returns
/// it with its new version. Tags it no longer has are marked removed at `now`. `heap_tags` is ignored: a heap's
/// links are written by [`change_heap_links`] and [`set_heap_links`]. A team parameter's own weight is written as
/// `0`, never the heap's: the heap's is in its use row (see [`update_heap_use`]). The owner is written too,
/// which is how a heap parameter becomes its team's (`Parameter::into_team`).
///
/// Returns `None` when the stored version differs; nothing is written then.
pub async fn update_parameter(
    db: &impl ConnectionTrait,
    parameter: &Parameter,
    expected: Version,
    now: Timestamp,
) -> Result<Option<Parameter>, StoreError> {
    let saved = Parameter {
        version: expected.next(),
        ..parameter.clone()
    };
    let id = id_to_db(parameter.id.as_uuid());
    let mut row = parameters::ActiveModel {
        name: Set(saved.name.as_str().to_owned()),
        archived_at: Set(saved.archived_at.map(Timestamp::as_millis)),
        version: Set(version_to_db(saved.version, TABLE, &id)?),
        ..Default::default()
    };
    (row.heap_id, row.team_id, row.weight) = match saved.owner {
        ParameterOwner::Heap(heap) => (
            Set(Some(id_to_db(heap.as_uuid()))),
            Set(None),
            Set(i32::from(saved.weight.get())),
        ),
        ParameterOwner::Team(team) => (Set(None), Set(Some(id_to_db(team.as_uuid()))), Set(0)),
    };
    let result = parameters::Entity::update_many()
        .set(row)
        .filter(parameters::Column::Id.eq(id.as_str()))
        .filter(parameters::Column::Version.eq(version_to_db(expected, TABLE, &id)?))
        .exec(db)
        .await?;
    if result.rows_affected != 1 {
        return Ok(None);
    }
    sync_options(db, &saved).await?;
    sync_tags(db, saved.id, &saved.tags, now).await?;
    Ok(Some(saved))
}

/// Every parameter of the team, archived ones included, by name ignoring case, then by ID. The team's own rows, not
/// as any heap sees them.
pub async fn list_team_parameters(db: &impl ConnectionTrait, team_id: TeamId) -> Result<Vec<Parameter>, StoreError> {
    let rows = parameters::Entity::find()
        .filter(parameters::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
        .all(db)
        .await?;
    let mut parameters = assemble(db, rows, Lock::None).await?;
    parameters.sort_by_cached_key(|parameter| (parameter.name.to_key(), parameter.id));
    Ok(parameters)
}

/// The names, with their IDs, of the parameters in use that are the team's or one of `heap_ids`' own. What a new
/// name must not repeat, ignoring case.
pub async fn list_names_in_use(
    db: &impl ConnectionTrait,
    team_id: TeamId,
    heap_ids: &[HeapId],
) -> Result<Vec<(ParameterId, ParameterName)>, StoreError> {
    let owned = Condition::any()
        .add(parameters::Column::TeamId.eq(id_to_db(team_id.as_uuid())))
        .add(parameters::Column::HeapId.is_in(heap_ids.iter().map(|id| id_to_db(id.as_uuid()))));
    parameters::Entity::find()
        .filter(owned)
        .filter(parameters::Column::ArchivedAt.is_null())
        .all(db)
        .await?
        .into_iter()
        .map(|row| {
            let read = RowReader {
                table: TABLE,
                id: &row.id,
            };
            let name = ParameterName::parse(&row.name).map_err(|e| read.corrupt(e.to_string()))?;
            Ok((ParameterId::from_uuid(read.uuid(&row.id)?), name))
        })
        .collect()
}

/// The use rows of `parameter_ids`, in every heap, stopped ones included.
pub async fn list_heap_uses(
    db: &impl ConnectionTrait,
    parameter_ids: &[ParameterId],
) -> Result<Vec<HeapUse>, StoreError> {
    let mut uses = Vec::new();
    for chunk in parameter_ids.chunks(IN_LIST_CHUNK) {
        let rows = heap_parameters::Entity::find()
            .filter(heap_parameters::Column::ParameterId.is_in(chunk.iter().map(|id| id_to_db(id.as_uuid()))))
            .all(db)
            .await?;
        for row in rows {
            uses.push(to_use(&row)?);
        }
    }
    uses.sort_by_key(|u| (u.parameter_id, u.heap_id));
    Ok(uses)
}

/// The heap's use row for `parameter_id`, read with a lock until the transaction ends, so a use or a stop that
/// waited for the heap lock reads what the last one wrote. It has to be a locking read: on MySQL the plain reads that
/// authorize the write come before the heap lock and fix the transaction's snapshot, so a plain read here could miss
/// a use committed while this write waited.
pub async fn lock_heap_use(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
) -> Result<Option<HeapUse>, StoreError> {
    heap_parameters::Entity::find_by_id((id_to_db(heap_id.as_uuid()), id_to_db(parameter_id.as_uuid())))
        .lock_exclusive()
        .one(db)
        .await?
        .map(|row| to_use(&row))
        .transpose()
}

/// Gives the heap a use row for the parameter, unless it has one: from `now`, stopped at `now`, at the default weight.
/// The caller then reads it with [`lock_heap_use`] and starts the use. A first use writes the row before it reads,
/// rather than reading the missing row with a lock: on MySQL that read takes a gap lock, and two first uses in two
/// heaps would each wait on the other's gap to insert. The row is written stopped so that whether it was there
/// before needn't be known, which MySQL's affected-row count doesn't tell for a skipped insert.
pub async fn ensure_heap_use(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let row = heap_parameters::ActiveModel {
        heap_id: Set(id_to_db(heap_id.as_uuid())),
        parameter_id: Set(id_to_db(parameter_id.as_uuid())),
        weight: Set(i32::from(Weight::DEFAULT.get())),
        used_at: Set(now.as_millis()),
        stopped_at: Set(Some(now.as_millis())),
    };
    heap_parameters::Entity::insert(row)
        .on_conflict_do_nothing()
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// Writes the weight and the stop time of an existing use row: using again clears `stopped_at`, stopping sets it.
pub async fn update_heap_use(db: &impl ConnectionTrait, heap_use: &HeapUse) -> Result<(), StoreError> {
    heap_parameters::Entity::update_many()
        .col_expr(heap_parameters::Column::Weight, i32::from(heap_use.weight.get()).into())
        .col_expr(
            heap_parameters::Column::StoppedAt,
            heap_use.stopped_at.map(Timestamp::as_millis).into(),
        )
        .filter(heap_parameters::Column::HeapId.eq(id_to_db(heap_use.heap_id.as_uuid())))
        .filter(heap_parameters::Column::ParameterId.eq(id_to_db(heap_use.parameter_id.as_uuid())))
        .exec(db)
        .await?;
    Ok(())
}

/// The items of `heap_id` that aren't closed and have a value for `parameter_id`, by ID.
///
/// A locking read, so it sees values written while the caller waited for the heap lock.
pub async fn list_open_items_with_value(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
) -> Result<Vec<ItemId>, StoreError> {
    let rows = item_parameter_values::Entity::find()
        .filter(item_parameter_values::Column::ParameterId.eq(id_to_db(parameter_id.as_uuid())))
        .filter(item_parameter_values::Column::OptionId.is_not_null())
        .lock_shared()
        .all(db)
        .await?;
    open_items_among(db, heap_id, rows.iter().map(|row| row.item_id.as_str())).await
}

/// Switches every item of `heap_id` that isn't closed from option `from` to option `to`, and bumps each switched
/// item's version, so an edit made from the old value fails instead of overwriting the switch. Closed items keep
/// `from`. Returns the switched items, by ID.
pub async fn switch_open_items(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    from: OptionId,
    to: OptionId,
) -> Result<Vec<ItemId>, StoreError> {
    let from = id_to_db(from.as_uuid());
    let rows = item_parameter_values::Entity::find()
        .filter(item_parameter_values::Column::OptionId.eq(from.as_str()))
        .lock_exclusive()
        .all(db)
        .await?;
    let switched = open_items_among(db, heap_id, rows.iter().map(|row| row.item_id.as_str())).await?;
    let ids: Vec<String> = switched.iter().map(|id| id_to_db(id.as_uuid())).collect();
    for chunk in ids.chunks(IN_LIST_CHUNK) {
        item_parameter_values::Entity::update_many()
            .col_expr(item_parameter_values::Column::OptionId, id_to_db(to.as_uuid()).into())
            .filter(item_parameter_values::Column::OptionId.eq(from.as_str()))
            .filter(item_parameter_values::Column::ItemId.is_in(chunk.iter().map(String::as_str)))
            .exec(db)
            .await?;
        items::Entity::update_many()
            .col_expr(items::Column::Version, Expr::col(items::Column::Version).add(1))
            .filter(items::Column::Id.is_in(chunk.iter().map(String::as_str)))
            .exec(db)
            .await?;
    }
    Ok(switched)
}

/// The items among `ids` that belong to `heap_id` and aren't closed, by ID. A locking read.
async fn open_items_among<'a>(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    ids: impl Iterator<Item = &'a str>,
) -> Result<Vec<ItemId>, StoreError> {
    let ids: Vec<&str> = ids.collect();
    let mut open = Vec::new();
    for chunk in ids.chunks(IN_LIST_CHUNK) {
        let rows = items::Entity::find()
            .filter(items::Column::HeapId.eq(id_to_db(heap_id.as_uuid())))
            .filter(items::Column::Id.is_in(chunk.iter().copied()))
            .filter(items::Column::ClosedAt.is_null())
            .lock_shared()
            .all(db)
            .await?;
        for row in rows {
            let read = RowReader {
                table: "items",
                id: &row.id,
            };
            open.push(ItemId::from_uuid(read.uuid(&row.id)?));
        }
    }
    open.sort();
    Ok(open)
}

/// Writes every option of `parameter` as it is now: options in use at their position, archived ones with their
/// replacement. Options without a row get one.
async fn sync_options(db: &impl ConnectionTrait, parameter: &Parameter) -> Result<(), StoreError> {
    let parameter_id = id_to_db(parameter.id.as_uuid());
    let existing: BTreeSet<String> = parameter_options::Entity::find()
        .filter(parameter_options::Column::ParameterId.eq(parameter_id.as_str()))
        .all(db)
        .await?
        .into_iter()
        .map(|row| row.id)
        .collect();
    let in_use = parameter
        .options
        .iter()
        .zip(0_i32..)
        .map(|(option, position)| (option.id, &option.label, Some(position), None));
    let archived = parameter.archived_options.iter().map(|option| {
        (
            option.id,
            &option.label,
            None,
            Some((option.archived_at, option.replaced_by)),
        )
    });
    // Options in use first, so a replacement's row exists before the archived option that points to it.
    for (id, label, position, archive) in in_use.chain(archived) {
        let id = id_to_db(id.as_uuid());
        let mut row = parameter_options::ActiveModel {
            id: Set(id.clone()),
            parameter_id: Set(parameter_id.clone()),
            label: Set(label.as_str().to_owned()),
            archived_at: Set(archive.map(|(at, _)| at.as_millis())),
            replaced_by_option_id: Set(archive.map(|(_, by)| id_to_db(by.as_uuid()))),
            ..Default::default()
        };
        if let Some(position) = position {
            row.position = Set(position);
        }
        if existing.contains(&id) {
            row.id = sea_orm::ActiveValue::NotSet;
            row.parameter_id = sea_orm::ActiveValue::NotSet;
            parameter_options::Entity::update_many()
                .set(row)
                .filter(parameter_options::Column::Id.eq(id.as_str()))
                .exec(db)
                .await?;
        } else {
            row.position = Set(position.unwrap_or(0));
            parameter_options::Entity::insert(row)
                .exec_without_returning(db)
                .await?;
        }
    }
    Ok(())
}

/// What it takes to make a set of links exactly the wanted tags.
struct LinkChanges<'a> {
    /// Active links to mark removed.
    remove: Vec<&'a str>,
    /// Removed links to make active again.
    restore: Vec<&'a str>,
    /// Tags with no row yet.
    add: Vec<&'a str>,
}

/// Compares the existing link rows, as `(tag_id, removed)`, with the wanted tags.
fn plan_links<'a>(rows: &'a [(&'a str, bool)], wanted: &'a BTreeSet<String>) -> LinkChanges<'a> {
    let known: HashMap<&str, bool> = rows.iter().copied().collect();
    LinkChanges {
        remove: rows
            .iter()
            .filter(|(tag, removed)| !removed && !wanted.contains(*tag))
            .map(|(tag, _)| *tag)
            .collect(),
        restore: wanted
            .iter()
            .map(String::as_str)
            .filter(|tag| known.get(tag) == Some(&true))
            .collect(),
        add: wanted
            .iter()
            .map(String::as_str)
            .filter(|tag| !known.contains_key(tag))
            .collect(),
    }
}

/// Makes the parameter's active tag links exactly `tags`: adds the missing ones and marks the others removed.
async fn sync_tags(
    db: &impl ConnectionTrait,
    parameter_id: ParameterId,
    tags: &BTreeSet<TagId>,
    now: Timestamp,
) -> Result<(), StoreError> {
    let parameter = id_to_db(parameter_id.as_uuid());
    let rows = parameter_tags::Entity::find()
        .filter(parameter_tags::Column::ParameterId.eq(parameter.as_str()))
        .all(db)
        .await?;
    let wanted: BTreeSet<String> = tags.iter().map(|id| id_to_db(id.as_uuid())).collect();
    let existing: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| (row.tag_id.as_str(), row.removed_at.is_some()))
        .collect();
    let changes = plan_links(&existing, &wanted);
    if !changes.remove.is_empty() {
        parameter_tags::Entity::update_many()
            .col_expr(parameter_tags::Column::RemovedAt, now.as_millis().into())
            .filter(parameter_tags::Column::ParameterId.eq(parameter.as_str()))
            .filter(parameter_tags::Column::TagId.is_in(changes.remove))
            .exec(db)
            .await?;
    }
    for tag in changes.restore {
        parameter_tags::Entity::update_many()
            .col_expr(parameter_tags::Column::AddedAt, now.as_millis().into())
            .col_expr(parameter_tags::Column::RemovedAt, Option::<i64>::None.into())
            .filter(parameter_tags::Column::ParameterId.eq(parameter.as_str()))
            .filter(parameter_tags::Column::TagId.eq(tag))
            .exec(db)
            .await?;
    }
    for tag in changes.add {
        let row = parameter_tags::ActiveModel {
            parameter_id: Set(parameter.clone()),
            tag_id: Set(tag.to_owned()),
            added_at: Set(now.as_millis()),
            removed_at: Set(None),
        };
        parameter_tags::Entity::insert(row).exec_without_returning(db).await?;
    }
    Ok(())
}

/// Makes the heap's active links of tags to the team parameter exactly `tags`, as [`sync_tags`] does for a
/// parameter's own links. The caller has checked the tags are the heap's and the parameter is a team parameter the
/// heap uses.
pub async fn set_heap_links(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
    tags: &BTreeSet<TagId>,
    now: Timestamp,
) -> Result<(), StoreError> {
    let rows = heap_link_rows(db, heap_id, parameter_id).await?;
    write_heap_links(db, heap_id, parameter_id, &rows, tags, now).await
}

/// Links the tags in `link` and unlinks those in `unlink` for the heap's links to the team parameter, leaving the
/// others as they are, and returns the active links before and after. A tag linked already or not linked is left
/// alone. The caller has checked the tags to link are the heap's, that none is in both sets, and that the parameter
/// is a team parameter the heap uses.
pub async fn change_heap_links(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
    link: &BTreeSet<TagId>,
    unlink: &BTreeSet<TagId>,
    now: Timestamp,
) -> Result<(BTreeSet<TagId>, BTreeSet<TagId>), StoreError> {
    let rows = heap_link_rows(db, heap_id, parameter_id).await?;
    let before = rows
        .iter()
        .filter(|row| row.removed_at.is_none())
        .map(|row| {
            let read = RowReader {
                table: "heap_parameter_tags",
                id: &row.heap_id,
            };
            read.uuid(&row.tag_id).map(TagId::from_uuid)
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let after: BTreeSet<TagId> = before
        .union(link)
        .filter(|tag| !unlink.contains(tag))
        .copied()
        .collect();
    if after != before {
        write_heap_links(db, heap_id, parameter_id, &rows, &after, now).await?;
    }
    Ok((before, after))
}

async fn heap_link_rows(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
) -> Result<Vec<heap_parameter_tags::Model>, StoreError> {
    Ok(heap_parameter_tags::Entity::find()
        .filter(heap_parameter_tags::Column::HeapId.eq(id_to_db(heap_id.as_uuid()).as_str()))
        .filter(heap_parameter_tags::Column::ParameterId.eq(id_to_db(parameter_id.as_uuid()).as_str()))
        .all(db)
        .await?)
}

/// Moves the heap's active links from `rows` to exactly `tags`.
async fn write_heap_links(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    parameter_id: ParameterId,
    rows: &[heap_parameter_tags::Model],
    tags: &BTreeSet<TagId>,
    now: Timestamp,
) -> Result<(), StoreError> {
    let heap = id_to_db(heap_id.as_uuid());
    let parameter = id_to_db(parameter_id.as_uuid());
    let wanted: BTreeSet<String> = tags.iter().map(|id| id_to_db(id.as_uuid())).collect();
    let existing: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| (row.tag_id.as_str(), row.removed_at.is_some()))
        .collect();
    let changes = plan_links(&existing, &wanted);
    let of_parameter = |query: sea_orm::UpdateMany<heap_parameter_tags::Entity>| {
        query
            .filter(heap_parameter_tags::Column::HeapId.eq(heap.as_str()))
            .filter(heap_parameter_tags::Column::ParameterId.eq(parameter.as_str()))
    };
    if !changes.remove.is_empty() {
        of_parameter(heap_parameter_tags::Entity::update_many())
            .col_expr(heap_parameter_tags::Column::RemovedAt, now.as_millis().into())
            .filter(heap_parameter_tags::Column::TagId.is_in(changes.remove))
            .exec(db)
            .await?;
    }
    for tag in changes.restore {
        of_parameter(heap_parameter_tags::Entity::update_many())
            .col_expr(heap_parameter_tags::Column::AddedAt, now.as_millis().into())
            .col_expr(heap_parameter_tags::Column::RemovedAt, Option::<i64>::None.into())
            .filter(heap_parameter_tags::Column::TagId.eq(tag))
            .exec(db)
            .await?;
    }
    for tag in changes.add {
        let row = heap_parameter_tags::ActiveModel {
            heap_id: Set(heap.clone()),
            parameter_id: Set(parameter.clone()),
            tag_id: Set(tag.to_owned()),
            added_at: Set(now.as_millis()),
            removed_at: Set(None),
        };
        heap_parameter_tags::Entity::insert(row)
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

async fn load_one(db: &impl ConnectionTrait, id: ParameterId, lock: Lock) -> Result<Option<Parameter>, StoreError> {
    let query = parameters::Entity::find_by_id(id_to_db(id.as_uuid()));
    let Some(row) = locked(query, lock).one(db).await? else {
        return Ok(None);
    };
    Ok(assemble(db, vec![row], child_lock(lock)).await?.pop())
}

async fn load_heap(db: &impl ConnectionTrait, heap_id: HeapId, lock: Lock) -> Result<Vec<Parameter>, StoreError> {
    Ok(load_heaps(db, &[heap_id], lock)
        .await?
        .remove(&heap_id)
        .unwrap_or_default())
}

/// The parameters of each of `heap_ids`, as [`list_parameters`] gives one heap's, read per chunk of heap IDs. Every
/// heap asked for has an entry, empty when it has no parameters. A team parameter used by several heaps of a chunk
/// is read once for the chunk and given to each with that heap's weight, stop time and links.
async fn load_heaps(
    db: &impl ConnectionTrait,
    heap_ids: &[HeapId],
    lock: Lock,
) -> Result<HashMap<HeapId, Vec<Parameter>>, StoreError> {
    let mut of_heap: HashMap<HeapId, Vec<Parameter>> = heap_ids.iter().map(|id| (*id, Vec::new())).collect();
    for chunk in heap_ids.chunks(IN_LIST_CHUNK) {
        let ids: Vec<String> = chunk.iter().map(|id| id_to_db(id.as_uuid())).collect();
        let query = parameters::Entity::find().filter(parameters::Column::HeapId.is_in(ids.iter().map(String::as_str)));
        let rows = locked(query, lock).all(db).await?;
        for parameter in assemble(db, rows, child_lock(lock)).await? {
            if let ParameterOwner::Heap(heap_id) = parameter.owner {
                of_heap.entry(heap_id).or_default().push(parameter);
            }
        }

        let uses = locked(
            heap_parameters::Entity::find()
                .filter(heap_parameters::Column::HeapId.is_in(ids.iter().map(String::as_str))),
            lock,
        )
        .all(db)
        .await?;
        if uses.is_empty() {
            continue;
        }
        let used: BTreeSet<&str> = uses.iter().map(|u| u.parameter_id.as_str()).collect();
        let mut team_rows = Vec::new();
        for used in used.into_iter().collect::<Vec<_>>().chunks(IN_LIST_CHUNK) {
            let query = parameters::Entity::find().filter(parameters::Column::Id.is_in(used.iter().copied()));
            team_rows.extend(locked(query, lock).all(db).await?);
        }
        let heap_links = locked(
            heap_parameter_tags::Entity::find()
                .filter(heap_parameter_tags::Column::HeapId.is_in(ids.iter().map(String::as_str)))
                .filter(heap_parameter_tags::Column::RemovedAt.is_null()),
            lock,
        )
        .all(db)
        .await?;
        let team_parameters: HashMap<String, Parameter> = assemble(db, team_rows, child_lock(lock))
            .await?
            .into_iter()
            .map(|parameter| (id_to_db(parameter.id.as_uuid()), parameter))
            .collect();
        for row in &uses {
            let Some(team_parameter) = team_parameters.get(&row.parameter_id) else {
                continue;
            };
            let heap_use = to_use(row)?;
            let mut team_parameter = team_parameter.clone();
            team_parameter.heap_tags = heap_links
                .iter()
                .filter(|link| link.heap_id == row.heap_id && link.parameter_id == row.parameter_id)
                .map(|link| {
                    let read = RowReader {
                        table: "heap_parameter_tags",
                        id: &link.heap_id,
                    };
                    read.uuid(&link.tag_id).map(TagId::from_uuid)
                })
                .collect::<Result<_, _>>()?;
            team_parameter.weight = heap_use.weight;
            team_parameter.archived_at = team_parameter.archived_at.or(heap_use.stopped_at);
            of_heap.entry(heap_use.heap_id).or_default().push(team_parameter);
        }
    }
    for parameters in of_heap.values_mut() {
        parameters.sort_by_cached_key(|parameter| (parameter.name.to_key(), parameter.id));
    }
    Ok(of_heap)
}

/// The parameters of `rows`, with their options and tag links read with `lock`.
async fn assemble(
    db: &impl ConnectionTrait,
    rows: Vec<parameters::Model>,
    lock: Lock,
) -> Result<Vec<Parameter>, StoreError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    let (mut options, mut links) = (Vec::new(), Vec::new());
    for chunk in ids.chunks(IN_LIST_CHUNK) {
        options.extend(
            locked(
                parameter_options::Entity::find()
                    .filter(parameter_options::Column::ParameterId.is_in(chunk.iter().copied())),
                lock,
            )
            .all(db)
            .await?,
        );
        links.extend(
            locked(
                parameter_tags::Entity::find()
                    .filter(parameter_tags::Column::ParameterId.is_in(chunk.iter().copied()))
                    .filter(parameter_tags::Column::RemovedAt.is_null()),
                lock,
            )
            .all(db)
            .await?,
        );
    }

    let mut options_of: HashMap<&str, Vec<&parameter_options::Model>> = HashMap::new();
    for option in &options {
        options_of.entry(option.parameter_id.as_str()).or_default().push(option);
    }
    let mut tags_of: HashMap<&str, Vec<&parameter_tags::Model>> = HashMap::new();
    for link in &links {
        tags_of.entry(link.parameter_id.as_str()).or_default().push(link);
    }
    rows.iter()
        .map(|row| {
            to_parameter(
                row,
                options_of.remove(row.id.as_str()).unwrap_or_default(),
                tags_of.remove(row.id.as_str()).unwrap_or_default(),
            )
        })
        .collect()
}

fn to_parameter(
    row: &parameters::Model,
    mut options: Vec<&parameter_options::Model>,
    links: Vec<&parameter_tags::Model>,
) -> Result<Parameter, StoreError> {
    let read = RowReader {
        table: TABLE,
        id: &row.id,
    };
    options.sort_by(|a, b| (a.position, &a.id).cmp(&(b.position, &b.id)));
    let mut in_use = Vec::new();
    let mut archived = Vec::new();
    for option in options {
        let id = OptionId::from_uuid(read.uuid(&option.id)?);
        let label = OptionLabel::parse(&option.label).map_err(|e| read.corrupt(format!("option label: {e}")))?;
        match (option.archived_at, option.replaced_by_option_id.as_deref()) {
            (None, None) => in_use.push(ParameterOption { id, label }),
            (Some(at), Some(by)) => archived.push(ArchivedOption {
                id,
                label,
                archived_at: read.timestamp(at)?,
                replaced_by: OptionId::from_uuid(read.uuid(by)?),
            }),
            _ => {
                return Err(read.corrupt(format!(
                    "option {} must have archived_at and replaced_by_option_id together",
                    option.id
                )));
            }
        }
    }
    archived.sort_by_key(|option| (option.archived_at, option.id));
    let tags = links
        .iter()
        .map(|link| read.uuid(&link.tag_id).map(TagId::from_uuid))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let weight = read.weight(row.weight)?;
    let owner = match (row.heap_id.as_deref(), row.team_id.as_deref()) {
        (Some(heap), None) => ParameterOwner::Heap(HeapId::from_uuid(read.uuid(heap)?)),
        (None, Some(team)) => ParameterOwner::Team(TeamId::from_uuid(read.uuid(team)?)),
        _ => return Err(read.corrupt("exactly one of heap_id and team_id must be set".to_owned())),
    };
    Ok(Parameter {
        id: ParameterId::from_uuid(read.uuid(&row.id)?),
        owner,
        name: ParameterName::parse(&row.name).map_err(|e| read.corrupt(e.to_string()))?,
        weight,
        options: in_use,
        archived_options: archived,
        tags,
        heap_tags: BTreeSet::new(),
        created_at: read.timestamp(row.created_at)?,
        archived_at: read.optional_timestamp(row.archived_at)?,
        version: read.version(row.version)?,
    })
}

fn to_use(row: &heap_parameters::Model) -> Result<HeapUse, StoreError> {
    let read = RowReader {
        table: USES_TABLE,
        id: &row.heap_id,
    };
    Ok(HeapUse {
        heap_id: HeapId::from_uuid(read.uuid(&row.heap_id)?),
        parameter_id: ParameterId::from_uuid(read.uuid(&row.parameter_id)?),
        weight: read.weight(row.weight)?,
        stopped_at: read.optional_timestamp(row.stopped_at)?,
    })
}
