//! Marking the Jira outbox from the audit insert.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use domain::audit::{AuditAction, EntityType};
use domain::handle::{Handle, ItemKey};
use domain::heap::{Heap, HeapPolicy};
use domain::item::{Item, ItemState, Kind, Need, NewItem, Title};
use domain::tag::{NewTag, Tag, TagColor, TagName, TagOwner};
use domain::team::Team;
use domain::text::Name;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{HeapId, ItemId, TagId, TeamId, Timestamp, UserId, Version};
use googletest::prelude::*;
use store::DatabaseConnection;
use store::audit::{NewAuditEntry, insert_audit_entries, insert_audit_entry};
use store::jira_links::{IssueLink, NewHeapLink};
use store::jira_outbox::Mark;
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
        priority_map: &BTreeMap::new(),
        time_zone: None,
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
        source: None,
        created_at: at(ms)?,
    })
}

async fn pending(world: &World) -> Result<Vec<(ItemId, i64, u32)>> {
    Ok(store::jira_outbox::list_pending(&world.db, 5, 50, &[])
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

#[gtest]
#[tokio::test]
async fn a_normal_mark_clears_the_heap_the_item_moved_out_of() -> Result<()> {
    // Arrange
    let world = world().await?;
    let item = insert_item(&world, &world.linked, "a1a1a").await?;
    store::jira_outbox::mark_moved_out(&world.db, item.id, world.linked.id, at(10)?).await?;
    let moved_out = |world: &World| {
        let db = world.db.clone();
        async move { store::jira_outbox::list_pending(&db, 5, 50, &[]).await }
    };
    expect_that!(
        moved_out(&world)
            .await?
            .iter()
            .map(|row| row.moved_out_of)
            .collect::<Vec<_>>(),
        elements_are![eq(&Some(world.linked.id))]
    );

    // Act
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 40)?,
    )
    .await?;

    // Assert
    expect_that!(
        moved_out(&world)
            .await?
            .iter()
            .map(|row| row.moved_out_of)
            .collect::<Vec<_>>(),
        elements_are![eq(&None)]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unlinked_heap_marks_nothing_and_linking_again_revives_the_row() -> Result<()> {
    // Arrange
    let world = world().await?;
    let item = insert_item(&world, &world.linked, "a1a1a").await?;
    let heap_id = world.linked.id;

    // Act
    let unlinked = store::jira_links::unlink_heap_link(&world.db, heap_id, at(5)?).await?;
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 10)?,
    )
    .await?;

    // Assert
    expect_that!(unlinked, eq(true));
    expect_that!(store::jira_links::find_heap_link(&world.db, heap_id).await?, none());
    expect_that!(store::jira_links::list_all_heap_links(&world.db).await?, is_empty());
    expect_that!(pending(&world).await?, is_empty());
    expect_that!(
        store::jira_links::unlink_heap_link(&world.db, heap_id, at(6)?).await?,
        eq(false)
    );

    // Act
    let link = NewHeapLink {
        heap_id,
        linked_by: world.user,
        epic_key: "PROJ-2",
        epic_id: "10002",
        project_id: "10000",
        issue_type: "Bug",
        priority_map: &BTreeMap::new(),
        time_zone: None,
    };
    store::jira_links::upsert_heap_link(&world.db, &link, at(20)?).await?;
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 30)?,
    )
    .await?;

    // Assert
    let revived = store::jira_links::find_heap_link(&world.db, heap_id).await?;
    expect_that!(
        revived.map(|link| (link.epic_key, link.issue_type)),
        some(eq(&("PROJ-2".to_owned(), "Bug".to_owned())))
    );
    expect_that!(pending(&world).await?, eq(&vec![(item.id, 30, 0)]));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn rows_of_held_heaps_are_left_out_of_the_read_and_counted() -> Result<()> {
    // Arrange
    let world = world().await?;
    let other = insert_heap(&world.db, world.team, "other").await?;
    let link = NewHeapLink {
        heap_id: other.id,
        linked_by: world.user,
        epic_key: "PROJ-3",
        epic_id: "10003",
        project_id: "10000",
        issue_type: "Task",
        priority_map: &BTreeMap::new(),
        time_zone: None,
    };
    store::jira_links::upsert_heap_link(&world.db, &link, at(0)?).await?;
    let held = insert_item(&world, &world.linked, "a1a1a").await?;
    let free = insert_item(&world, &other, "b2b2b").await?;
    for (heap, item, ms) in [(&world.linked, &held, 10), (&other, &free, 20)] {
        insert_audit_entry(
            &world.db,
            &entry(&world, heap, (EntityType::Item, *item.id.as_uuid()), ms)?,
        )
        .await?;
    }

    // Act
    let read = store::jira_outbox::list_pending(&world.db, 5, 1, &[world.linked.id]).await?;
    let counted = store::jira_outbox::count_pending_in_heaps(&world.db, 5, &[world.linked.id]).await?;

    // Assert
    expect_that!(
        read.iter().map(|row| row.item_id).collect::<Vec<_>>(),
        eq(&vec![free.id])
    );
    expect_that!(counted, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_row_that_changed_since_it_was_read_is_not_deleted() -> Result<()> {
    // Arrange
    let world = world().await?;
    let item = insert_item(&world, &world.linked, "a1a1a").await?;
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 10)?,
    )
    .await?;
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *item.id.as_uuid()), 20)?,
    )
    .await?;

    // Act
    store::jira_outbox::delete_if_unchanged(&world.db, item.id, at(10)?).await?;

    // Assert
    expect_that!(pending(&world).await?, eq(&vec![(item.id, 20, 0)]));

    // Act
    store::jira_outbox::delete_if_unchanged(&world.db, item.id, at(20)?).await?;

    // Assert
    expect_that!(pending(&world).await?, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_tags_items_in_linked_heaps_are_marked_and_no_others() -> Result<()> {
    // Arrange
    let world = world().await?;
    let tag = Tag::new(
        TagId::from_uuid(Uuid::now_v7()),
        TagOwner::Team(world.team),
        NewTag {
            name: TagName::parse("ops")?,
            description: None,
            color: None,
        },
        TagColor::Blue,
        at(0)?,
    );
    store::tags::insert_tag(&world.db, &tag).await?;
    let tagged = |item: Item| Item {
        tags: BTreeSet::from([tag.id]),
        ..item
    };
    let carried = tagged(insert_item(&world, &world.linked, "a1a1a").await?);
    store::items::update_item(&world.db, &carried, Version::INITIAL, at(1)?).await?;
    insert_item(&world, &world.linked, "b2b2b").await?;
    let elsewhere = tagged(insert_item(&world, &world.unlinked, "c3c3c").await?);
    store::items::update_item(&world.db, &elsewhere, Version::INITIAL, at(1)?).await?;
    let removed = tagged(insert_item(&world, &world.linked, "d4d4d").await?);
    let removed = store::items::update_item(&world.db, &removed, Version::INITIAL, at(1)?)
        .await?
        .context("tagged")?;
    let version = removed.version;
    store::items::update_item(
        &world.db,
        &Item {
            tags: BTreeSet::new(),
            ..removed
        },
        version,
        at(2)?,
    )
    .await?
    .context("untagged")?;

    // Act
    store::jira_outbox::mark_tag_items(&world.db, tag.id, at(10)?).await?;

    // Assert
    expect_that!(pending(&world).await?, eq(&vec![(carried.id, 10, 0)]));
    Ok(())
}

async fn insert_issue(world: &World, item: &Item, key: &str) -> Result<()> {
    let link = IssueLink {
        issue_id: key.to_owned(),
        issue_key: key.to_owned(),
        description_hash: None,
        jira_text_hash: None,
        context_hash: None,
    };
    store::jira_links::insert_issue_link(&world.db, item.id, &link, at(0)?).await?;
    Ok(())
}

async fn insert_closed_item(world: &World, heap: &Heap, key: &str) -> Result<Item> {
    let mut item = insert_item(world, heap, key).await?;
    item.state = ItemState::Done {
        closed_at: at(1)?,
        closed_by: Some(world.user),
    };
    store::items::update_item(&world.db, &item, item.version, at(1)?)
        .await?
        .context("the item was written meanwhile")
}

/// In the linked heap: an open item with an issue, a closed one with an issue, an open one with none and a closed one
/// with none. In the unlinked heap: an open item with an issue. Answers the items that a slug change marks.
async fn slug_world(world: &World) -> Result<Vec<ItemId>> {
    let open = insert_item(world, &world.linked, "a1a1a").await?;
    insert_issue(world, &open, "PROJ-2").await?;
    let closed = insert_closed_item(world, &world.linked, "b2b2b").await?;
    insert_issue(world, &closed, "PROJ-3").await?;
    let new = insert_item(world, &world.linked, "c3c3c").await?;
    insert_closed_item(world, &world.linked, "d4d4d").await?;
    let elsewhere = insert_item(world, &world.unlinked, "e5e5e").await?;
    insert_issue(world, &elsewhere, "PROJ-4").await?;
    Ok(vec![open.id, closed.id, new.id])
}

fn marked_at_10(items: &[ItemId]) -> Vec<(ItemId, i64, u32)> {
    items.iter().map(|id| (*id, 10, 0)).collect()
}

#[gtest]
#[tokio::test]
async fn a_linked_heaps_items_with_issues_and_open_ones_are_marked_and_no_others() -> Result<()> {
    // Arrange
    let world = world().await?;
    let marked = slug_world(&world).await?;

    // Act
    store::jira_outbox::mark_heap_items(&world.db, &[world.linked.id, world.unlinked.id], at(10)?).await?;

    // Assert
    expect_that!(pending(&world).await?, eq(&marked_at_10(&marked)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_teams_linked_heaps_items_with_issues_and_open_ones_are_marked_and_no_other_teams() -> Result<()> {
    // Arrange
    let world = world().await?;
    let marked = slug_world(&world).await?;
    let other_team = Team {
        id: TeamId::from_uuid(Uuid::now_v7()),
        slug: Handle::parse("other", Field::Slug)?,
        name: Name::parse("Other")?,
        personal_user: None,
        created_at: at(0)?,
        version: Version::INITIAL,
    };
    store::teams::insert_team(&world.db, &other_team).await?;
    let other_heap = insert_heap(&world.db, other_team.id, "theirs").await?;
    let other_link = NewHeapLink {
        heap_id: other_heap.id,
        linked_by: world.user,
        epic_key: "PROJ-9",
        epic_id: "10009",
        project_id: "10000",
        issue_type: "Task",
        priority_map: &BTreeMap::new(),
        time_zone: None,
    };
    store::jira_links::upsert_heap_link(&world.db, &other_link, at(0)?).await?;
    let theirs = insert_item(&world, &other_heap, "f6f6f").await?;
    insert_issue(&world, &theirs, "PROJ-5").await?;

    // Act
    store::jira_outbox::mark_team_items(&world.db, world.team, at(10)?).await?;

    // Assert
    expect_that!(pending(&world).await?, eq(&marked_at_10(&marked)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn ordinary_rows_are_listed_before_bulk_rows_even_older_ones() -> Result<()> {
    // Arrange
    let world = world().await?;
    let a = insert_item(&world, &world.linked, "a1a1a").await?;
    let b = insert_item(&world, &world.linked, "b2b2b").await?;
    let c = insert_item(&world, &world.linked, "c3c3c").await?;
    store::jira_outbox::mark_heap_items(&world.db, &[world.linked.id], at(1)?).await?;
    store::jira_outbox::mark_items(&world.db, &[c.id], at(2)?, Mark::Ordinary).await?;

    // Act
    let all = pending(&world).await?;
    let first = store::jira_outbox::list_pending(&world.db, 5, 1, &[]).await?;

    // Assert
    let bulk_first = if a.id.as_uuid() < b.id.as_uuid() {
        [a.id, b.id]
    } else {
        [b.id, a.id]
    };
    expect_that!(
        all.iter().map(|row| row.0).collect::<Vec<_>>(),
        eq(&vec![c.id, bulk_first[0], bulk_first[1]])
    );
    expect_that!(first.iter().map(|row| row.item_id).collect::<Vec<_>>(), eq(&vec![c.id]));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_ordinary_mark_on_a_pending_bulk_row_makes_it_ordinary() -> Result<()> {
    // Arrange
    let world = world().await?;
    let a = insert_item(&world, &world.linked, "a1a1a").await?;
    let b = insert_item(&world, &world.linked, "b2b2b").await?;
    store::jira_outbox::mark_items(&world.db, &[a.id, b.id], at(1)?, Mark::Bulk).await?;

    // Act
    insert_audit_entry(
        &world.db,
        &entry(&world, &world.linked, (EntityType::Item, *b.id.as_uuid()), 2)?,
    )
    .await?;

    // Assert
    expect_that!(
        pending(&world).await?,
        elements_are![eq(&(b.id, 2, 0)), eq(&(a.id, 1, 0))]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_bulk_mark_on_a_pending_ordinary_row_keeps_it_ordinary() -> Result<()> {
    // Arrange: `b` is made first, so its id is lower and it would come first if both rows were bulk.
    let world = world().await?;
    let b = insert_item(&world, &world.linked, "b2b2b").await?;
    let a = insert_item(&world, &world.linked, "a1a1a").await?;
    store::jira_outbox::mark_items(&world.db, &[a.id], at(1)?, Mark::Ordinary).await?;

    // Act
    store::jira_outbox::mark_items(&world.db, &[a.id, b.id], at(2)?, Mark::Bulk).await?;

    // Assert
    expect_that!(
        pending(&world).await?,
        elements_are![eq(&(a.id, 2, 0)), eq(&(b.id, 2, 0))]
    );
    Ok(())
}
