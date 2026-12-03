//! The migration that takes back open turns with no recorded opener, on a database that already has turns: such a
//! turn ends as taken back, and a turn with an opener or one that already ended is left as it was.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

/// Migrations before the one that takes back unrecorded turns.
const BEFORE_TAKE_BACK: u32 = 58;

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
async fn an_open_turn_with_no_opener_is_taken_back() -> Result<()> {
    // Arrange: an open turn with no opener (50), an open turn opened by Ada (51) and an ended turn with no opener
    // (52).
    let db = store::testing::database_before_migration(BEFORE_TAKE_BACK).await?;
    insert_user(&db, 10, "ada").await?;
    run(
        &db,
        &format!(
            "INSERT INTO teams (id, slug, name, created_at, version) VALUES ('{}', 'infra', 'Infra', 0, 1)",
            id(1)
        ),
    )
    .await?;
    insert_heap(&db, 30, 1, "a").await?;
    insert_item(&db, 40, 30, "k3x9a").await?;
    insert_item(&db, 41, 30, "m4y8b").await?;
    insert_item(&db, 42, 30, "n5z7c").await?;
    insert_turn(&db, 50, 40, None, None).await?;
    insert_turn(&db, 51, 41, Some(10), None).await?;
    insert_turn(&db, 52, 42, None, Some(500)).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT id, ended_at, end_kind FROM item_turns ORDER BY id".to_owned(),
        ))
        .await?;
    let found = rows
        .iter()
        .map(|row| {
            let ended: Option<i64> = row.try_get("", "ended_at")?;
            let kind: Option<String> = row.try_get("", "end_kind")?;
            Ok((row.try_get::<String>("", "id")?, ended.is_some(), kind))
        })
        .collect::<Result<Vec<_>>>()?;
    expect_that!(
        found,
        elements_are![
            eq(&(id(50), true, Some("taken_back".to_owned()))),
            eq(&(id(51), false, None)),
            eq(&(id(52), true, Some("reached".to_owned()))),
        ]
    );
    Ok(())
}
