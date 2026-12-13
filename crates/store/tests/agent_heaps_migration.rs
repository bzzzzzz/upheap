//! The agent heaps migration on a database that already has turns: each person gets the heaps where they opened a
//! turn that is still open, once each, and nothing for ended turns or turns with no recorded opener.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

/// Migrations before the agent heaps one.
const BEFORE_AGENT_HEAPS: u32 = 57;

async fn run(db: &DatabaseConnection, sql: &str) -> Result<()> {
    db.execute_unprepared(sql).await.with_context(|| sql.to_owned())?;
    Ok(())
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).hyphenated().to_string()
}

async fn insert_user(db: &DatabaseConnection, n: u128, name: &str) -> Result<()> {
    run(
        db,
        &format!(
            "INSERT INTO users (id, email, display_name, created_at, version) \
             VALUES ('{}', '{name}@example.com', '{name}', 0, 1)",
            id(n)
        ),
    )
    .await
}

async fn insert_heap(db: &DatabaseConnection, n: u128, team: u128, slug: &str) -> Result<()> {
    run(
        db,
        &format!(
            "INSERT INTO heaps (id, team_id, slug, name, age_weight, deadline_weight, value_weight, need_weight, \
             created_at, version) VALUES ('{}', '{}', '{slug}', '{slug}', 10, 10, 10, 10, 0, 1)",
            id(n),
            id(team)
        ),
    )
    .await
}

async fn insert_item(db: &DatabaseConnection, n: u128, heap: u128, key: &str) -> Result<()> {
    // `key` is reserved on MySQL, which quotes it with backticks; SQLite and Postgres take double quotes.
    let column = match db.get_database_backend() {
        DbBackend::MySql => "`key`",
        _ => "\"key\"",
    };
    run(
        db,
        &format!(
            "INSERT INTO items (id, heap_id, {column}, title, state, need, created_at, version) \
             VALUES ('{}', '{}', '{key}', 'Item', 'open', 'expected', 0, 1)",
            id(n),
            id(heap)
        ),
    )
    .await
}

/// A turn on `item`, opened by `opener` (or nobody), ended at `ended_at` or still open.
async fn insert_turn(
    db: &DatabaseConnection,
    n: u128,
    item: u128,
    opener: Option<u128>,
    ended_at: Option<i64>,
) -> Result<()> {
    let opener = opener.map_or("NULL".to_owned(), |user| format!("'{}'", id(user)));
    let (ended_at, end_kind) = ended_at.map_or(("NULL".to_owned(), "NULL"), |at| (at.to_string(), "'reached'"));
    run(
        db,
        &format!(
            "INSERT INTO item_turns (id, send_id, item_id, reach, goal, opened_by, source, opened_at, ended_at, \
             end_kind, failed_runs) \
             VALUES ('{}', '{}', '{}', 'one', 'with_context', {opener}, 'go_ahead', 100, {ended_at}, {end_kind}, 0)",
            id(n),
            id(n),
            id(item)
        ),
    )
    .await
}

#[gtest]
#[tokio::test]
async fn each_person_gets_the_heaps_of_their_open_turns() -> Result<()> {
    // Arrange: Ada (10) has an open turn in heap A (30) and an ended one in B (31); Ben (11) has two open turns in A;
    // an open turn with no opener is in C (32).
    let db = store::testing::database_before_migration(BEFORE_AGENT_HEAPS).await?;
    insert_user(&db, 10, "ada").await?;
    insert_user(&db, 11, "ben").await?;
    run(
        &db,
        &format!(
            "INSERT INTO teams (id, slug, name, created_at, version) VALUES ('{}', 'infra', 'Infra', 0, 1)",
            id(1)
        ),
    )
    .await?;
    insert_heap(&db, 30, 1, "a").await?;
    insert_heap(&db, 31, 1, "b").await?;
    insert_heap(&db, 32, 1, "c").await?;
    insert_item(&db, 40, 30, "k3x9a").await?;
    insert_item(&db, 41, 30, "m4y8b").await?;
    insert_item(&db, 42, 31, "n5z7c").await?;
    insert_item(&db, 43, 32, "p6w6d").await?;
    insert_turn(&db, 50, 40, Some(10), None).await?;
    insert_turn(&db, 51, 42, Some(10), Some(500)).await?;
    insert_turn(&db, 52, 40, Some(11), None).await?;
    insert_turn(&db, 53, 41, Some(11), None).await?;
    insert_turn(&db, 54, 43, None, None).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT user_id, heap_id, removed_at FROM agent_heaps ORDER BY user_id, heap_id".to_owned(),
        ))
        .await?;
    let found = rows
        .iter()
        .map(|row| {
            let removed: Option<i64> = row.try_get("", "removed_at")?;
            Ok((
                row.try_get::<String>("", "user_id")?,
                row.try_get::<String>("", "heap_id")?,
                removed,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    expect_that!(
        found,
        elements_are![eq(&(id(10), id(30), None)), eq(&(id(11), id(30), None))]
    );
    Ok(())
}
