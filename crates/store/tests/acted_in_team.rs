//! Which audit entries show that a member acted in a team: entries written by someone on their way out of the team,
//! or already out of it, don't.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use anyhow::{Context, Result};
use domain::audit::{AuditAction, EntityType};
use domain::handle::Handle;
use domain::team::Team;
use domain::text::Name;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{TeamId, Timestamp, UserId, Version};
use googletest::prelude::*;
use serde_json::json;
use store::audit::NewAuditEntry;
use uuid::Uuid;

/// Leaving and lifting a block are written as the person, but not as an act in the team, so a re-add at the same
/// instant still finds them not having acted.
#[gtest]
#[tokio::test]
async fn leaving_and_lifting_a_block_are_not_acts_in_the_team() -> Result<()> {
    let db = store::testing::fresh_database().await?;
    let now = Timestamp::from_millis(1_000).context("in range")?;
    let user = User {
        id: UserId::from_uuid(Uuid::now_v7()),
        username: Handle::parse("grace", Field::Username)?,
        email: Email::parse("grace@example.com")?,
        display_name: DisplayName::parse("Grace")?,
        created_at: now,
        version: Version::INITIAL,
    };
    store::users::insert_user(&db, &user).await?;
    let team = Team {
        id: TeamId::from_uuid(Uuid::now_v7()),
        slug: Handle::parse("team", Field::Slug)?,
        name: Name::parse("Team")?,
        personal_user: None,
        created_at: now,
        version: Version::INITIAL,
    };
    store::teams::insert_team(&db, &team).await?;
    for action in [AuditAction::MemberLeft, AuditAction::TeamAddBlockLifted] {
        let entry = NewAuditEntry {
            id: Uuid::now_v7(),
            team_id: team.id,
            heap_id: None,
            actor: user.id,
            action,
            entity_type: EntityType::User,
            entity_id: *user.id.as_uuid(),
            diff: json!({}),
            run_id: None,
            source: None,
            created_at: now,
        };
        store::audit::insert_audit_entry(&db, &entry).await?;
    }

    let latest = store::audit::find_latest_entry_times_by_actor(&db, team.id, &[user.id]).await?;

    expect_that!(latest.get(&user.id), none());
    Ok(())
}
