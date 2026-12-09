//! The signed-in-at migration on a database that already has authorization codes and sign-ins: each counts from its
//! own start, as it did.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection, Statement};
use uuid::Uuid;

/// Migrations before the signed-in-at one.
const BEFORE_SIGNED_IN_AT: u32 = 76;

async fn run(db: &DatabaseConnection, sql: &str) -> Result<()> {
    db.execute_unprepared(sql).await.with_context(|| sql.to_owned())?;
    Ok(())
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).hyphenated().to_string()
}

async fn signed_in_at(db: &DatabaseConnection, table: &str) -> Result<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!("SELECT signed_in_at FROM {table}"),
        ))
        .await?
        .context("no row")?;
    Ok(row.try_get::<i64>("", "signed_in_at")?)
}

#[gtest]
#[tokio::test]
async fn an_existing_code_and_sign_in_count_from_their_own_start() -> Result<()> {
    // Arrange: Ada has a code and a sign-in, both made at 1000.
    let db = store::testing::database_before_migration(BEFORE_SIGNED_IN_AT).await?;
    run(
        &db,
        &format!(
            "INSERT INTO users (id, email, display_name, created_at, version) \
             VALUES ('{}', 'ada@example.test', 'Ada', 0, 1)",
            id(1)
        ),
    )
    .await?;
    run(
        &db,
        &format!(
            "INSERT INTO oauth_token_families (id, user_id, client_id, created_at) \
             VALUES ('{}', '{}', 'upheap-cli', 1000)",
            id(2),
            id(1)
        ),
    )
    .await?;
    run(
        &db,
        &format!(
            "INSERT INTO oauth_auth_codes (code_hash, user_id, client_id, redirect_uri, code_challenge, created_at, \
             expires_at) VALUES ('{}', '{}', 'upheap-cli', 'http://127.0.0.1:1/callback', '{}', 1000, 2000)",
            "a".repeat(64),
            id(1),
            "c".repeat(43)
        ),
    )
    .await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    expect_that!(signed_in_at(&db, "oauth_token_families").await?, eq(1000));
    expect_that!(signed_in_at(&db, "oauth_auth_codes").await?, eq(1000));
    Ok(())
}
