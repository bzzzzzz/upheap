//! Marking the Jira outbox from the audit insert.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use domain::audit::{AuditAction, EntityType};
use domain::handle::{Handle, ItemKey};
use domain::heap::{Heap, HeapPolicy};
use domain::item::{Item, Kind, Need, NewItem, Title};
use domain::team::Team;
use domain::text::Name;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{HeapId, ItemId, TeamId, Timestamp, UserId, Version};
use googletest::prelude::*;
use store::DatabaseConnection;
use store::audit::{NewAuditEntry, insert_audit_entries, insert_audit_entry};
use store::jira_links::NewHeapLink;
use uuid::Uuid;

struct World {
    db: DatabaseConnection,
    user: UserId,
    team: TeamId,
    linked: Heap,
    unlinked: Heap,
}

fn at(ms: i64) -> Result<Timestamp> {
    Timestamp::from_millis(ms).context("in range")
}

async fn insert_heap(db: &DatabaseConnection, team: TeamId, slug: &str) -> Result<Heap> {
    let heap = Heap {
        id: HeapId::from_uuid(Uuid::now_v7()),
        team_id: team,
        slug: Handle::parse(slug, Field::Slug)?,
        name: Name::parse(slug)?,
        policy: HeapPolicy::default(),
        context: None,
        links: Vec::new(),
        tag_order: Vec::new(),
        agents_prepare: false,
        origin_id: None,
        archived_at: None,
        parent_id: None,
        archived_with_id: None,
        version: Version::INITIAL,
    };
    store::heaps::insert_heap(db, &heap, at(0)?).await?;
    Ok(heap)
}

async fn world() -> Result<World> {
    let db = store::testing::fresh_database().await?;
    let user = User {
        id: UserId::from_uuid(Uuid::now_v7()),
        username: Handle::parse("sam", Field::Username)?,
        email: Email::parse("sam@example.com")?,
        display_name: DisplayName::parse("Sam")?,
        created_at: at(0)?,
        version: Version::INITIAL,
    };
    store::users::insert_user(&db, &user).await?;
    let team = Team {
        id: TeamId::from_uuid(Uuid::now_v7()),
        slug: Handle::parse("team", Field::Slug)?,
        name: Name::parse("Team")?,
        personal_user: None,
        created_at: at(0)?,
        version: Version::INITIAL,
    };
    store::teams::insert_team(&db, &team).await?;
    let linked = insert_heap(&db, team.id, "linked").await?;
    let unlinked = insert_heap(&db, team.id, "unlinked").await?;
    let link = NewHeapLink {
        heap_id: linked.id,
        linked_by: user.id,
        epic_key: "PROJ-1",
        epic_id: "10001",
        project_id: "10000",
        issue_type: "Task",
    };
    store::jira_links::upsert_heap_link(&db, &link, at(0)?).await?;
    Ok(World {
        db,
        user: user.id,
        team: team.id,
        linked,
        unlinked,
    })
}

async fn insert_item(world: &World, heap: &Heap, key: &str) -> Result<Item> {
    let fields = NewItem {
        kind: Kind::Task,
        title: Title::parse("Rotate the certs")?,
        description: None,
        need: Need::Expected,
        effort: None,
        impact: None,
        due: None,
        arrives_at: Some(at(0)?),
        tags: BTreeSet::new(),
        parameters: BTreeMap::new(),
        origin: None,
        blocked_by: None,
    };
    let item = Item::new(
        ItemId::from_uuid(Uuid::now_v7()),
        heap.id,
        ItemKey::parse(key)?,
        fields,
        world.user,
        at(0)?,
    );
    store::items::insert_item(&world.db, &item).await?;
    Ok(item)
}

fn entry(world: &World, heap: &Heap, entity: (EntityType, Uuid), ms: i64) -> Result<NewAuditEntry> {
    Ok(NewAuditEntry {
        id: Uuid::now_v7(),
        team_id: world.team,
        heap_id: Some(heap.id),
        actor: world.user,
        action: AuditAction::ItemUpdated,
        entity_type: entity.0,
        entity_id: entity.1,
        diff: serde_json::json!({}),
        run_id: None,
        created_at: at(ms)?,
    })
}

async fn pending(world: &World) -> Result<Vec<(ItemId, i64, u32)>> {
    Ok(store::jira_outbox::list_pending(&world.db, 5, 50)
        .await?
        .into_iter()
        .map(|row| (row.item_id, row.changed_at.as_millis(), row.attempts))
        .collect())
}

#[gtest]
#[tokio::test]
async fn an_item_entry_in_a_linked_heap_marks_the_item_through_both_insert_functions() -> Result<()> {
    // Arrange
    let world = world().await?;
    let one = insert_item(&world, &world.linked, "a1a1a").await?;
    let two = insert_item(&world, &world.linked, "b2b2b").await?;

    // Act
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *one.id.as_uuid()), 10)?,
    )
    .await?;
    insert_audit_entries(
        &world.db,
        &[
            entry(&world, &world.linked, (EntityType::Item, *two.id.as_uuid()), 20)?,
            entry(&world, &world.linked, (EntityType::Item, *two.id.as_uuid()), 30)?,
        ],
    )
    .await?;

    // Assert
    expect_that!(pending(&world).await?, eq(&vec![(one.id, 10, 0), (two.id, 30, 0)]));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn entries_of_unlinked_heaps_and_of_heaps_mark_nothing() -> Result<()> {
    // Arrange
    let world = world().await?;
    let elsewhere = insert_item(&world, &world.unlinked, "a1a1a").await?;

    // Act
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.unlinked, (EntityType::Item, *elsewhere.id.as_uuid()), 10)?,
    )
    .await?;
    insert_audit_entry(
        &world.db,
        &entry(
            &world,
            &world.linked,
            (EntityType::Heap, *world.linked.id.as_uuid()),
            20,
        )?,
    )
    .await?;

    // Assert
    expect_that!(pending(&world).await?, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn marking_again_resets_the_attempts() -> Result<()> {
    // Arrange
    let world = world().await?;
    let item = insert_item(&world, &world.linked, "a1a1a").await?;
    let first = entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 10)?;
    insert_audit_entry(&world.db, &first).await?;
    store::jira_outbox::record_attempt(&world.db, item.id).await?;
    store::jira_outbox::record_attempt(&world.db, item.id).await?;
    expect_that!(pending(&world).await?, eq(&vec![(item.id, 10, 2)]));

    // Act
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 40)?,
    )
    .await?;

    // Assert
    expect_that!(pending(&world).await?, eq(&vec![(item.id, 40, 0)]));
    Ok(())
}
