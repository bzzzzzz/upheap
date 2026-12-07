//! Search and the closed list read any number of heaps: their `IN` lists are chunked, and the rows of the chunks
//! merge in the order one query would give. 2,000 heaps span four chunks, so these tests check the merge across
//! chunks; a single `IN` list of 2,000 IDs would also pass on every backend's bound-parameter limit.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use domain::handle::{Handle, ItemKey};
use domain::heap::{Heap, HeapPolicy};
use domain::item::{Description, Item, ItemState, Kind, Need, NewItem, Title};
use domain::team::Team;
use domain::text::Name;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{HeapId, ItemId, TeamId, Timestamp, UserId, Version};
use googletest::prelude::*;
use store::DatabaseConnection;
use uuid::Uuid;

const HEAPS: usize = 2_000;

fn at(millis: i64) -> Result<Timestamp> {
    Timestamp::from_millis(millis).context("in range")
}

struct Fixture {
    db: DatabaseConnection,
    user: UserId,
    heaps: Vec<HeapId>,
}

async fn team_with_heaps() -> Result<Fixture> {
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
    let mut heaps = Vec::with_capacity(HEAPS);
    for number in 0..HEAPS {
        let heap = Heap {
            id: HeapId::from_uuid(Uuid::now_v7()),
            team_id: team.id,
            slug: Handle::parse(&format!("heap-{number}"), Field::Slug)?,
            name: Name::parse(&format!("Heap {number}"))?,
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
        store::heaps::insert_heap(&db, &heap, at(0)?).await?;
        heaps.push(heap.id);
    }
    Ok(Fixture {
        db,
        user: user.id,
        heaps,
    })
}

/// Adds an item titled `title` to `heap_id`, closed at `closed_at` when given.
async fn add_item(f: &Fixture, heap_id: HeapId, key: &str, title: &str, closed_at: Option<i64>) -> Result<ItemId> {
    let fields = NewItem {
        kind: Kind::Note,
        title: Title::parse(title)?,
        description: Description::parse("")?,
        need: Need::Expected,
        effort: None,
        impact: None,
        due: None,
        arrives_at: None,
        tags: BTreeSet::new(),
        parameters: BTreeMap::new(),
        origin: None,
        blocked_by: None,
    };
    let mut item = Item::new(
        ItemId::from_uuid(Uuid::now_v7()),
        heap_id,
        ItemKey::parse(key)?,
        fields,
        f.user,
        at(0)?,
    );
    if let Some(closed_at) = closed_at {
        item.state = ItemState::Done {
            closed_at: at(closed_at)?,
            closed_by: Some(f.user),
        };
    }
    store::items::insert_item(&f.db, &item).await?;
    Ok(item.id)
}

#[gtest]
#[tokio::test]
async fn search_over_more_heaps_than_one_chunk_finds_items_of_every_chunk() -> Result<()> {
    // Arrange
    let f = team_with_heaps().await?;
    let first = add_item(&f, f.heaps[0], "k3x9a", "Rotate the certs", Some(5)).await?;
    let last = add_item(&f, f.heaps[HEAPS - 1], "k3x9b", "Rotate the keys", None).await?;

    // Act
    let found = store::items::search_items(&f.db, &f.heaps, None, "rotate", 10).await?;
    let limited = store::items::search_items(&f.db, &f.heaps, None, "rotate", 1).await?;

    // Assert: open before closed, whatever chunk each is in.
    expect_that!(
        found.iter().map(|item| item.id).collect::<Vec<_>>(),
        elements_are![eq(&last), eq(&first)]
    );
    expect_that!(
        limited.iter().map(|item| item.id).collect::<Vec<_>>(),
        elements_are![eq(&last)]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn search_puts_the_item_with_the_key_first_across_chunks() -> Result<()> {
    // Arrange
    let f = team_with_heaps().await?;
    let open = add_item(&f, f.heaps[0], "k3x9a", "Rotate the certs", None).await?;
    let keyed = add_item(&f, f.heaps[HEAPS - 1], "k3x9b", "Unrelated", Some(5)).await?;

    // Act
    let found = store::items::search_items(&f.db, &f.heaps, Some(ItemKey::parse("k3x9b")?), "rotate", 10).await?;

    // Assert
    expect_that!(
        found.iter().map(|item| item.id).collect::<Vec<_>>(),
        elements_are![eq(&keyed), eq(&open)]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_closed_list_over_more_heaps_than_one_chunk_keeps_the_most_recent_across_chunks() -> Result<()> {
    // Arrange
    let f = team_with_heaps().await?;
    add_item(&f, f.heaps[0], "k3x9a", "Oldest", Some(10)).await?;
    let newest = add_item(&f, f.heaps[HEAPS - 1], "k3x9b", "Newest", Some(30)).await?;
    let middle = add_item(&f, f.heaps[HEAPS / 2], "k3x9c", "Middle", Some(20)).await?;

    // Act
    let closed = store::items::list_closed_items_of_heaps(&f.db, &f.heaps, None, 2).await?;

    // Assert
    expect_that!(
        closed.iter().map(|item| item.id).collect::<Vec<_>>(),
        elements_are![eq(&newest), eq(&middle)]
    );
    Ok(())
}
