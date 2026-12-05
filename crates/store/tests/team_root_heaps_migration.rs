//! The team root heaps migration on a database that already has teams and heaps: every team gets one heap with no
//! parent, and the heaps that had none sit under it.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use domain::HeapId;
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection};
use uuid::Uuid;

/// Migrations before the team root heaps one.
const BEFORE_ROOTS: u32 = 64;

async fn run(db: &DatabaseConnection, sql: &str) -> Result<()> {
    db.execute_unprepared(sql).await.with_context(|| sql.to_owned())?;
    Ok(())
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

async fn insert_user(db: &DatabaseConnection, n: u128) -> Result<()> {
    run(
        db,
        &format!(
            "INSERT INTO users (id, email, display_name, created_at, version) \
             VALUES ('{0}', 'u{n}@example.com', 'User', 0, 1)",
            id(n).hyphenated()
        ),
    )
    .await
}

/// A team; `personal_user` makes it that user's personal team.
async fn insert_team(
    db: &DatabaseConnection,
    n: u128,
    slug: &str,
    name: &str,
    personal_user: Option<u128>,
) -> Result<()> {
    let personal = personal_user.map_or("NULL".to_owned(), |user| format!("'{}'", id(user).hyphenated()));
    run(
        db,
        &format!(
            "INSERT INTO teams (id, slug, name, personal_user_id, created_at, version) \
             VALUES ('{}', '{slug}', '{name}', {personal}, 0, 1)",
            id(n).hyphenated()
        ),
    )
    .await
}

/// A heap with the given slug, under `parent` if given and archived if `archived`.
async fn insert_heap(
    db: &DatabaseConnection,
    n: u128,
    team: u128,
    slug: &str,
    parent: Option<u128>,
    archived: bool,
) -> Result<()> {
    let parent = parent.map_or("NULL".to_owned(), |parent| format!("'{}'", id(parent).hyphenated()));
    let archived_at = if archived { "5" } else { "NULL" };
    run(
        db,
        &format!(
            "INSERT INTO heaps (id, team_id, slug, name, age_weight, deadline_weight, value_weight, need_weight, \
             created_at, version, parent_id, archived_at) \
             VALUES ('{}', '{}', '{slug}', '{slug}', 10, 10, 10, 10, 0, 1, {parent}, {archived_at})",
            id(n).hyphenated(),
            id(team).hyphenated()
        ),
    )
    .await
}

async fn heap(db: &DatabaseConnection, n: u128) -> Result<domain::heap::Heap> {
    store::heaps::find_heap(db, HeapId::from_uuid(id(n)))
        .await?
        .context("heap")
}

/// The heaps of the team that have no parent.
async fn roots(db: &DatabaseConnection, team: u128) -> Result<Vec<domain::heap::Heap>> {
    let team = domain::TeamId::from_uuid(id(team));
    Ok(store::heaps::list_heaps_for_teams(db, &[team])
        .await?
        .into_iter()
        .filter(|heap| heap.parent_id.is_none())
        .collect())
}

#[gtest]
#[tokio::test]
async fn a_shared_team_gets_a_root_over_its_top_level_heaps_and_a_taken_slug_gets_a_suffix() -> Result<()> {
    // Arrange: two top-level heaps (one archived), a child of the first, and a heap with the team's own slug.
    let db = store::testing::database_before_migration(BEFORE_ROOTS).await?;
    insert_team(&db, 10, "infra", "Infrastructure", None).await?;
    insert_heap(&db, 20, 10, "ops", None, false).await?;
    insert_heap(&db, 21, 10, "old", None, true).await?;
    insert_heap(&db, 22, 10, "kernel", Some(20), false).await?;
    insert_heap(&db, 23, 10, "infra", None, false).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let roots = roots(&db, 10).await?;
    expect_that!(roots.len(), eq(1));
    let root = &roots[0];
    expect_that!(root.name.as_str(), eq("Infrastructure"));
    expect_that!(root.slug.as_str(), eq("infra-2"));
    expect_that!(root.is_archived(), eq(false));
    expect_that!(root.version.get(), eq(1));
    expect_that!(root.policy, eq(domain::heap::HeapPolicy::default()));
    for n in [20, 21, 23] {
        expect_that!(heap(&db, n).await?.parent_id, some(eq(root.id)));
    }
    let old = heap(&db, 21).await?;
    expect_that!(old.is_archived(), eq(true));
    expect_that!(old.archived_with_id, none());
    let kernel = heap(&db, 22).await?;
    expect_that!(kernel.parent_id, some(eq(HeapId::from_uuid(id(20)))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_personal_teams_personal_heap_stays_the_root_and_the_others_move_under_it() -> Result<()> {
    // Arrange
    let db = store::testing::database_before_migration(BEFORE_ROOTS).await?;
    insert_user(&db, 1).await?;
    insert_team(&db, 10, "user1", "User", Some(1)).await?;
    insert_heap(&db, 20, 10, "personal", None, false).await?;
    insert_heap(&db, 21, 10, "side", None, false).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let roots = roots(&db, 10).await?;
    expect_that!(
        roots.iter().map(|heap| heap.id).collect::<Vec<_>>(),
        elements_are![eq(&HeapId::from_uuid(id(20)))]
    );
    expect_that!(heap(&db, 21).await?.parent_id, some(eq(HeapId::from_uuid(id(20)))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_personal_teams_first_heap_is_the_root_whatever_its_slug() -> Result<()> {
    // Arrange: the heap sign-up made was re-slugged, and a later one took "personal".
    let db = store::testing::database_before_migration(BEFORE_ROOTS).await?;
    insert_user(&db, 1).await?;
    insert_team(&db, 10, "user1", "User", Some(1)).await?;
    insert_heap(&db, 20, 10, "inbox", None, false).await?;
    insert_heap(&db, 21, 10, "personal", None, false).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let roots = roots(&db, 10).await?;
    expect_that!(
        roots.iter().map(|heap| heap.id).collect::<Vec<_>>(),
        elements_are![eq(&HeapId::from_uuid(id(20)))]
    );
    expect_that!(heap(&db, 21).await?.parent_id, some(eq(HeapId::from_uuid(id(20)))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_personal_team_without_its_personal_heap_in_place_gets_a_new_one() -> Result<()> {
    // Arrange: "personal" was archived.
    let db = store::testing::database_before_migration(BEFORE_ROOTS).await?;
    insert_user(&db, 1).await?;
    insert_team(&db, 10, "user1", "User", Some(1)).await?;
    insert_heap(&db, 20, 10, "personal", None, true).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let roots = roots(&db, 10).await?;
    expect_that!(roots.len(), eq(1));
    expect_that!(roots[0].name.as_str(), eq("Personal"));
    expect_that!(roots[0].slug.as_str(), eq("personal-2"));
    expect_that!(heap(&db, 20).await?.parent_id, some(eq(roots[0].id)));
    expect_that!(heap(&db, 20).await?.is_archived(), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_shared_team_with_no_heaps_gets_a_root() -> Result<()> {
    // Arrange
    let db = store::testing::database_before_migration(BEFORE_ROOTS).await?;
    insert_team(&db, 10, "infra", "Infrastructure", None).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let roots = roots(&db, 10).await?;
    expect_that!(roots.len(), eq(1));
    expect_that!(roots[0].slug.as_str(), eq("infra"));
    expect_that!(roots[0].name.as_str(), eq("Infrastructure"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_second_run_after_an_interrupted_one_reuses_the_root_it_made() -> Result<()> {
    // Arrange: a run that made the root but stopped before moving every heap under it, and wasn't recorded.
    let db = store::testing::database_before_migration(BEFORE_ROOTS).await?;
    insert_team(&db, 10, "infra", "Infrastructure", None).await?;
    insert_heap(&db, 20, 10, "ops", None, false).await?;
    store::run_migrations(&db).await?;
    let first = roots(&db, 10).await?;
    insert_heap(&db, 21, 10, "left", None, false).await?;
    run(
        &db,
        "DELETE FROM seaql_migrations WHERE version = 'm20270105_000065_team_root_heaps'",
    )
    .await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let roots = roots(&db, 10).await?;
    expect_that!(
        roots.iter().map(|heap| heap.id).collect::<Vec<_>>(),
        elements_are![eq(&first[0].id)]
    );
    expect_that!(heap(&db, 20).await?.parent_id, some(eq(first[0].id)));
    expect_that!(heap(&db, 21).await?.parent_id, some(eq(first[0].id)));
    Ok(())
}
