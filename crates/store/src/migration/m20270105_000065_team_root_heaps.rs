//! Gives every team one root heap, the heap with no parent, and puts every other top-level heap under it.
//!
//! No schema changes: the root is the team's heap whose `parent_id` is `NULL`. For each team:
//!
//! - A shared team gets a new heap named after the team, with the team's slug, or the first free `-2`, `-3`, ... among
//!   its heaps, and the default weights. Every heap of the team that had no parent, archived ones included, now sits
//!   under it. Their `archived_at` and `archived_with_id` are kept, so an archived heap stays archived and can be
//!   unarchived later, since the root is active.
//! - A personal team keeps its first heap, the one sign-up made, as the root if that heap is active and has no parent,
//!   whatever it is called now. Otherwise it gets a new heap named "Personal" as above. Every other top-level heap
//!   moves under the root.
//! - A team with no heaps gets its root too.
//!
//! It runs in one transaction on every database, so a run that stops part-way leaves nothing behind and the next start
//! runs it again from the start: a second pass over half-migrated teams would give them a second root.
//!
//! No audit entry is written: no data migration writes any, the entry's actor is required, and a team may have no
//! members to be it. Forward only: an older server run on the migrated data could make top-level heaps again, and
//! nothing repairs them.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use domain::handle::Handle;
use domain::validation::Field;
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::ConnectionTrait;
use uuid::Uuid;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// The root of a personal team, as sign-up makes it.
const PERSONAL_NAME: &str = "Personal";
const PERSONAL_SLUG: &str = "personal";

/// The weights `HeapPolicy::default()` gave a new heap when this migration was written: the tags weight is off.
const DEFAULT_WEIGHT: i32 = 10;
const TAGS_WEIGHT_OFF: i32 = 0;

#[derive(DeriveIden)]
enum Teams {
    Table,
    Id,
    Slug,
    Name,
    PersonalUserId,
}

#[derive(DeriveIden)]
enum Heaps {
    Table,
    Id,
    TeamId,
    Slug,
    Name,
    NeedWeight,
    AgeWeight,
    DeadlineWeight,
    ValueWeight,
    TagsWeight,
    TagOrder,
    Context,
    AgentsPrepare,
    OriginId,
    CreatedAt,
    ArchivedAt,
    ParentId,
    ArchivedWithId,
    Version,
}

/// A team's heap, as far as this migration needs it.
struct HeapRow {
    id: String,
    slug: String,
    created_at: i64,
    active: bool,
    top_level: bool,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    /// One transaction on SQLite and MySQL too, which sea-orm runs without one by default.
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let now = <i64 as std::convert::TryFrom<u128>>::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| DbErr::Migration(format!("the clock is before 1970: {error}")))?
                .as_millis(),
        )
        .map_err(|error| DbErr::Migration(format!("the clock is out of range: {error}")))?;

        let mut heaps: BTreeMap<String, Vec<HeapRow>> = BTreeMap::new();
        let rows = db
            .query_all(
                &Query::select()
                    .columns([
                        Heaps::Id,
                        Heaps::TeamId,
                        Heaps::Slug,
                        Heaps::CreatedAt,
                        Heaps::ArchivedAt,
                        Heaps::ParentId,
                    ])
                    .from(Heaps::Table)
                    .to_owned(),
            )
            .await?;
        for row in rows {
            let team: String = row.try_get("", "team_id")?;
            let archived_at: Option<i64> = row.try_get("", "archived_at")?;
            let parent_id: Option<String> = row.try_get("", "parent_id")?;
            heaps.entry(team).or_default().push(HeapRow {
                id: row.try_get("", "id")?,
                slug: row.try_get("", "slug")?,
                created_at: row.try_get("", "created_at")?,
                active: archived_at.is_none(),
                top_level: parent_id.is_none(),
            });
        }

        let teams = db
            .query_all(
                &Query::select()
                    .columns([Teams::Id, Teams::Slug, Teams::Name, Teams::PersonalUserId])
                    .from(Teams::Table)
                    .to_owned(),
            )
            .await?;
        for team in teams {
            let id: String = team.try_get("", "id")?;
            let slug: String = team.try_get("", "slug")?;
            let name: String = team.try_get("", "name")?;
            let personal: Option<String> = team.try_get("", "personal_user_id")?;
            let team_heaps = heaps.remove(&id).unwrap_or_default();

            // A personal team's first heap is the one sign-up made.
            let existing_root = team_heaps
                .iter()
                .min_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)))
                .filter(|first| personal.is_some() && first.active && first.top_level);
            let root = match existing_root.map(|heap| heap.id.clone()) {
                Some(root) => root,
                None => {
                    let (name, slug) = if personal.is_some() {
                        (PERSONAL_NAME.to_owned(), PERSONAL_SLUG.to_owned())
                    } else {
                        (name, slug)
                    };
                    let taken: BTreeSet<&str> = team_heaps.iter().map(|heap| heap.slug.as_str()).collect();
                    insert_root(db, &id, &name, &free_slug(&slug, &taken)?, now).await?
                }
            };
            db.execute(
                &Query::update()
                    .table(Heaps::Table)
                    .value(Heaps::ParentId, root.clone())
                    .and_where(Expr::col(Heaps::TeamId).eq(id))
                    .and_where(Expr::col(Heaps::ParentId).is_null())
                    .and_where(Expr::col(Heaps::Id).ne(root))
                    .to_owned(),
            )
            .await?;
        }
        Ok(())
    }
}

/// `slug`, or the first of `slug-2`, `slug-3`, ... that isn't in `taken`.
fn free_slug(slug: &str, taken: &BTreeSet<&str>) -> Result<String, DbErr> {
    let base = Handle::parse(slug, Field::Slug)
        .map_err(|error| DbErr::Migration(format!("the slug {slug} is not a handle: {error}")))?;
    let mut candidate = base.clone();
    let mut n = 1;
    while taken.contains(candidate.as_str()) {
        n += 1;
        candidate = base.with_suffix(n);
    }
    Ok(candidate.as_str().to_owned())
}

/// Inserts an active heap with the default weights and no parent, and returns its ID.
async fn insert_root(
    db: &impl ConnectionTrait,
    team_id: &str,
    name: &str,
    slug: &str,
    now: i64,
) -> Result<String, DbErr> {
    let id = Uuid::now_v7().hyphenated().to_string();
    db.execute(
        &Query::insert()
            .into_table(Heaps::Table)
            .columns([
                Heaps::Id,
                Heaps::TeamId,
                Heaps::Slug,
                Heaps::Name,
                Heaps::NeedWeight,
                Heaps::AgeWeight,
                Heaps::DeadlineWeight,
                Heaps::ValueWeight,
                Heaps::TagsWeight,
                Heaps::TagOrder,
                Heaps::Context,
                Heaps::AgentsPrepare,
                Heaps::OriginId,
                Heaps::CreatedAt,
                Heaps::ArchivedAt,
                Heaps::ParentId,
                Heaps::ArchivedWithId,
                Heaps::Version,
            ])
            .values_panic([
                id.clone().into(),
                team_id.into(),
                slug.into(),
                name.into(),
                DEFAULT_WEIGHT.into(),
                DEFAULT_WEIGHT.into(),
                DEFAULT_WEIGHT.into(),
                DEFAULT_WEIGHT.into(),
                TAGS_WEIGHT_OFF.into(),
                Option::<String>::None.into(),
                Option::<String>::None.into(),
                false.into(),
                Option::<String>::None.into(),
                now.into(),
                Option::<i64>::None.into(),
                Option::<String>::None.into(),
                Option::<String>::None.into(),
                1.into(),
            ])
            .to_owned(),
    )
    .await?;
    Ok(id)
}
