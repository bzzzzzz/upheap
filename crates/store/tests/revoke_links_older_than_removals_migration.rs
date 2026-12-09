//! The migration that revokes invite links older than a removal from their team, on a database from before removing
//! a member revoked the team's links: a working link made at or before a removal is revoked as the removal would
//! have done, and the other links are left as they were.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use googletest::prelude::*;
use store::{ConnectionTrait, DatabaseConnection, Statement};
use uuid::Uuid;

/// Migrations before the one that revokes links older than a removal.
const BEFORE_REVOKE: u32 = 77;

const DAY: i64 = 24 * 60 * 60 * 1000;

async fn run(db: &DatabaseConnection, sql: &str) -> Result<()> {
    db.execute_unprepared(sql).await.with_context(|| sql.to_owned())?;
    Ok(())
}

fn id(n: u128) -> String {
    Uuid::from_u128(n).hyphenated().to_string()
}

async fn insert_link(db: &DatabaseConnection, n: u128, created_at: i64, revoked_at: Option<i64>) -> Result<()> {
    let (revoked_at, revoked_by) = revoked_at.map_or(("NULL".to_owned(), "NULL".to_owned()), |at| {
        (at.to_string(), format!("'{}'", id(10)))
    });
    run(
        db,
        &format!(
            "INSERT INTO invite_links (id, team_id, token, created_by, created_at, revoked_at, revoked_by, version) \
             VALUES ('{}', '{}', 'token-{n}', '{}', {created_at}, {revoked_at}, {revoked_by}, 1)",
            id(n),
            id(1),
            id(10)
        ),
    )
    .await
}

async fn insert_audit(db: &DatabaseConnection, n: u128, actor: u128, action: &str, created_at: i64) -> Result<()> {
    run(
        db,
        &format!(
            "INSERT INTO audit_log (id, team_id, heap_id, actor_user_id, action, entity_type, entity_id, diff, \
             created_at) VALUES ('{}', '{}', NULL, '{}', '{action}', 'team_member', '{}', '{{}}', {created_at})",
            id(n),
            id(1),
            id(actor),
            id(12)
        ),
    )
    .await
}

#[gtest]
#[tokio::test]
async fn a_working_link_older_than_a_removal_is_revoked_by_the_removal() -> Result<()> {
    // Arrange: Ana removed Sam two days ago and Ben removed him again yesterday, and Sam left by choice an hour ago.
    // Link 50 was made before both removals, 51 in the same millisecond as Ana's, 52 after both, 53 before them but
    // already revoked. 54 was made, and ended, before any removal; 55 is past its week, made before a removal that
    // came within it.
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let db = store::testing::database_before_migration(BEFORE_REVOKE).await?;
    for (n, name) in [(10, "ana"), (11, "ben"), (12, "sam")] {
        run(
            &db,
            &format!(
                "INSERT INTO users (id, email, display_name, created_at, version) \
                 VALUES ('{}', '{name}@example.test', '{name}', 0, 1)",
                id(n)
            ),
        )
        .await?;
    }
    run(
        &db,
        &format!(
            "INSERT INTO teams (id, slug, name, created_at, version) VALUES ('{}', 'acme', 'Acme', 0, 1)",
            id(1)
        ),
    )
    .await?;
    let (ana_removal, ben_removal) = (now - 2 * DAY, now - DAY);
    insert_audit(&db, 20, 10, "member_removed", ana_removal).await?;
    insert_audit(&db, 21, 11, "member_removed", ben_removal).await?;
    insert_audit(&db, 22, 12, "member_left", now - DAY / 24).await?;
    insert_link(&db, 50, now - 3 * DAY, None).await?;
    insert_link(&db, 51, ana_removal, None).await?;
    insert_link(&db, 52, ben_removal + 1, None).await?;
    insert_link(&db, 53, now - 3 * DAY, Some(now - 3 * DAY + 1)).await?;
    insert_audit(&db, 23, 10, "member_removed", now - 20 * DAY).await?;
    insert_link(&db, 54, now - 30 * DAY, None).await?;
    insert_link(&db, 55, now - 25 * DAY, None).await?;

    // Act
    store::run_migrations(&db).await?;

    // Assert
    let rows = db
        .query_all_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT id, revoked_at, revoked_by, version FROM invite_links ORDER BY id".to_owned(),
        ))
        .await?;
    let links = rows
        .iter()
        .map(|row| {
            Ok((
                row.try_get::<String>("", "id")?,
                row.try_get::<Option<i64>>("", "revoked_at")?,
                row.try_get::<Option<String>>("", "revoked_by")?,
                row.try_get::<i32>("", "version")?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    expect_that!(
        links,
        elements_are![
            eq(&(id(50), Some(ana_removal), Some(id(10)), 2)),
            eq(&(id(51), Some(ana_removal), Some(id(10)), 2)),
            eq(&(id(52), None, None, 1)),
            eq(&(id(53), Some(now - 3 * DAY + 1), Some(id(10)), 1)),
            eq(&(id(54), None, None, 1)),
            eq(&(id(55), None, None, 1)),
        ]
    );
    Ok(())
}
