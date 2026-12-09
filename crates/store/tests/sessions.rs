//! Web sign-in sessions. Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use domain::handle::Handle;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{Duration, Timestamp, UserId, Version};
use googletest::prelude::*;
use uuid::Uuid;

fn at(minutes: i64) -> Result<Timestamp> {
    Timestamp::from_millis(Duration::from_minutes(minutes).as_millis()).context("in range")
}

/// A stand-in for the token hash named `name`, as long as a real one. The column is `char(64)`, which Postgres pads
/// with spaces, so a shorter key would come back from a read different from how it went in.
fn hash(name: &str) -> String {
    format!("{name:-<64}")
}

#[gtest]
#[tokio::test]
async fn the_sweep_deletes_expired_sessions_with_their_id_tokens_and_keeps_live_ones() -> Result<()> {
    // Arrange
    let db = store::testing::fresh_database().await?;
    let user = User {
        id: UserId::from_uuid(Uuid::now_v7()),
        username: Handle::parse("ada", Field::Username)?,
        email: Email::parse("ada@example.com")?,
        display_name: DisplayName::parse("Ada")?,
        created_at: at(0)?,
        version: Version::INITIAL,
    };
    store::users::insert_user(&db, &user).await?;
    store::sessions::insert_session(&db, &hash("ended"), user.id, at(0)?, at(10)?, Some("id-token")).await?;
    store::sessions::insert_session(&db, &hash("live"), user.id, at(0)?, at(20)?, Some("id-token")).await?;

    // Act
    let swept = store::sessions::delete_expired_sessions(&db, at(10)?, 10).await?;

    // Assert
    expect_that!(swept, eq(1));
    expect_that!(store::sessions::delete_session(&db, &hash("ended")).await?, none());
    expect_that!(
        store::sessions::delete_session(&db, &hash("live")).await?,
        some(eq("id-token"))
    );
    Ok(())
}
