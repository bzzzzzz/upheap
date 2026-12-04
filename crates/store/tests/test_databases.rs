//! The databases `store::testing::fresh_database` hands out: each one is fully migrated and independent of the
//! others. On MySQL and Postgres they are copies of a template database, so these tests check the copies.

use anyhow::Result;
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection, Statement};

async fn count(db: &DatabaseConnection, table: &str) -> Result<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!("SELECT COUNT(*) FROM {table}"),
        ))
        .await?
        .ok_or_else(|| anyhow::anyhow!("COUNT returned no row"))?;
    Ok(row.try_get_by_index(0)?)
}

#[gtest]
#[tokio::test]
async fn copies_are_fully_migrated() -> Result<()> {
    // Arrange / Act
    let first = store::testing::fresh_database().await?;
    let second = store::testing::fresh_database().await?;

    // Assert
    for db in [&first, &second] {
        expect_that!(store::pending_migrations(db).await?, eq(0));
        expect_that!(
            count(db, "seaql_migrations").await?,
            eq(store::testing::migration_count() as i64)
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn copies_are_independent() -> Result<()> {
    // Arrange
    let first = store::testing::fresh_database().await?;
    let second = store::testing::fresh_database().await?;

    // Act
    first
        .execute_unprepared(
            "INSERT INTO users (id, email, display_name, created_at, version) \
             VALUES ('00000000-0000-0000-0000-000000000001', 'a@example.com', 'a', 0, 1)",
        )
        .await?;

    // Assert
    expect_that!(count(&first, "users").await?, eq(1));
    expect_that!(count(&second, "users").await?, eq(0));
    Ok(())
}
