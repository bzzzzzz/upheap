//! The run comments shown migration on a database that already has runs: a run starts having been shown the comments
//! its item has, and a run on an item with none, 0.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

/// Migrations before the run comments shown one.
const BEFORE_COMMENTS_SHOWN: u32 = 69;

async fn run(db: &DatabaseConnection, sql: &str) -> Result<()> {
    db.execute_unprepared(sql).await.with_context(|| sql.to_owned())?;
    Ok(())
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).hyphenated().to_string()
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

async fn insert_comment(db: &DatabaseConnection, n: u128, item: u128, number: u32) -> Result<()> {
    run(
        db,
        &format!(
            "INSERT INTO item_comments (id, item_id, number, body, created_by, created_at) \
             VALUES ('{}', '{}', {number}, 'A comment', '{}', 0)",
            id(n),
            id(item),
            id(10)
        ),
    )
    .await
}

/// A run, not ended, on `item`, with a turn of its own.
async fn insert_run(db: &DatabaseConnection, n: u128, item: u128) -> Result<()> {
    run(
        db,
        &format!(
            "INSERT INTO item_turns (id, send_id, item_id, reach, goal, opened_by, source, opened_at, failed_runs) \
             VALUES ('{0}', '{0}', '{1}', 'one', 'with_context', '{2}', 'go_ahead', 100, 0)",
            id(n),
            id(item),
            id(10)
        ),
    )
    .await?;
    run(
        db,
        &format!(
            "INSERT INTO item_runs (id, item_id, turn_id, user_id, started_at, heard_at, from_stage) \
             VALUES ('{0}', '{1}', '{0}', '{2}', 100, 100, 'as_written')",
            id(n),
            id(item),
            id(10)
        ),
    )
    .await
}

#[gtest]
#[tokio::test]
async fn an_existing_run_has_been_shown_the_comments_its_item_has() -> Result<()> {
    // Arrange: a run on an item with comments 1 to 3 (50), and a run on an item with none (51).
    let db = store::testing::database_before_migration(BEFORE_COMMENTS_SHOWN).await?;
    run(
        &db,
        &format!(
            "INSERT INTO users (id, email, display_name, created_at, version) \
             VALUES ('{}', 'ada@example.com', 'ada', 0, 1)",
            id(10)
        ),
    )
    .await?;
    run(
        &db,
        &format!(
            "INSERT INTO teams (id, slug, name, created_at, version) VALUES ('{}', 'infra', 'Infra', 0, 1)",
            id(1)
        ),
    )
    .await?;
    run(
        &db,
        &format!(
            "INSERT INTO heaps (id, team_id, slug, name, age_weight, deadline_weight, value_weight, need_weight, \
             created_at, version) VALUES ('{}', '{}', 'a', 'a', 10, 10, 10, 10, 0, 1)",
            id(30),
            id(1)
        ),
    )
    .await?;
    insert_item(&db, 40, 30, "k3x9a").await?;
    insert_item(&db, 41, 30, "m4y8b").await?;
    for number in 1..=3 {
        insert_comment(&db, 60 + u128::from(number), 40, number).await?;
    }
    insert_run(&db, 50, 40).await?;
    insert_run(&db, 51, 41).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT id, comments_shown FROM item_runs ORDER BY id".to_owned(),
        ))
        .await?;
    let found = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String>("", "id")?,
                row.try_get::<i32>("", "comments_shown")?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    expect_that!(found, elements_are![eq(&(id(50), 3)), eq(&(id(51), 0))]);
    Ok(())
}
