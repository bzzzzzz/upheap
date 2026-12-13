//! Search, the closed list, the history and the parameters of many heaps read any number of heaps: their `IN` lists
//! are chunked, and the rows of the chunks merge as one query would give them. 2,000 heaps span four chunks, so these
//! tests check the merge across chunks; a single `IN` list of 2,000 IDs would also pass on every backend's
//! bound-parameter limit.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use domain::audit::{AuditAction, EntityType};
use domain::handle::{Handle, ItemKey};
use domain::heap::{Heap, HeapPolicy};
use domain::item::{Description, Item, ItemState, Kind, Need, NewItem, Title};
use domain::parameter::{NewParameter, OptionLabel, Parameter, ParameterName, ParameterOption, ParameterOwner, Weight};
use domain::tag::{NewTag, Tag, TagColor, TagName, TagOwner};
use domain::team::Team;
use domain::text::Name;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{HeapId, ItemId, OptionId, ParameterId, TagId, TeamId, Timestamp, UserId, Version};
use googletest::prelude::*;
use store::DatabaseConnection;
use store::audit::{AuditCursor, AuditQuery, AuditScope, NewAuditEntry};
use store::parameters::HeapUse;
use uuid::Uuid;

const HEAPS: usize = 2_000;

fn at(millis: i64) -> Result<Timestamp> {
    Timestamp::from_millis(millis).context("in range")
}

struct Fixture {
    db: DatabaseConnection,
    user: UserId,
    team: TeamId,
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
        team: team.id,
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

/// Records an entry of `action` about a new entity in `heap_id` at `created_at`, and returns its ID.
async fn add_entry(f: &Fixture, heap_id: HeapId, action: AuditAction, created_at: i64) -> Result<Uuid> {
    let entry = NewAuditEntry {
        id: Uuid::now_v7(),
        team_id: f.team,
        heap_id: Some(heap_id),
        actor: f.user,
        action,
        entity_type: EntityType::Item,
        entity_id: Uuid::now_v7(),
        diff: serde_json::json!({}),
        run_id: None,
        source: None,
        created_at: at(created_at)?,
    };
    store::audit::insert_audit_entry(&f.db, &entry).await?;
    Ok(entry.id)
}

#[gtest]
#[tokio::test]
async fn the_history_over_more_heaps_than_one_chunk_pages_through_every_chunk_in_order() -> Result<()> {
    // Arrange: two groups, the first spanning two chunks and the second reading item creations only.
    let f = team_with_heaps().await?;
    let all = AuditAction::ALL.to_vec();
    let groups = vec![
        (f.heaps[..HEAPS / 2].to_vec(), all.clone()),
        (f.heaps[HEAPS / 2..].to_vec(), vec![AuditAction::ItemCreated]),
    ];
    let mut expected = Vec::new();
    // Interleaved across chunks, with entries of different chunks in the same millisecond.
    for (number, (heap, created_at)) in [
        (0, 50),
        (HEAPS - 1, 50),
        (499, 40),
        (500, 50),
        (HEAPS / 2, 30),
        (999, 30),
    ]
    .into_iter()
    .enumerate()
    {
        let action = if number % 2 == 0 {
            AuditAction::ItemCreated
        } else {
            AuditAction::ItemUpdated
        };
        let id = add_entry(&f, f.heaps[heap], action, created_at).await?;
        // The second group doesn't read updates.
        if heap < HEAPS / 2 || action == AuditAction::ItemCreated {
            expected.push((created_at, id));
        }
    }
    expected.sort_by(|a, b| b.cmp(a));
    let expected: Vec<Uuid> = expected.into_iter().map(|(_, id)| id).collect();
    let query = AuditQuery {
        scope: AuditScope::Heaps(&groups),
        entity_id: None,
        actions: &all,
        after: None,
        limit: 2,
    };

    // Act
    let mut paged = Vec::new();
    let mut after = None;
    loop {
        let page = store::audit::list_audit_entries(&f.db, AuditQuery { after, ..query }).await?;
        let Some(last) = page.last() else { break };
        after = Some(AuditCursor {
            created_at: last.created_at,
            id: last.id,
        });
        paged.extend(page.iter().map(|entry| entry.id));
    }
    let whole = store::audit::list_audit_entries(&f.db, AuditQuery { limit: 100, ..query }).await?;

    // Assert
    expect_that!(whole.iter().map(|entry| entry.id).collect::<Vec<_>>(), eq(&expected));
    expect_that!(paged, eq(&expected));
    Ok(())
}

/// Inserts a parameter named `name` with one option, owned by `owner`.
async fn add_parameter(f: &Fixture, owner: ParameterOwner, name: &str) -> Result<Parameter> {
    let parameter = Parameter::new(
        ParameterId::from_uuid(Uuid::now_v7()),
        owner,
        NewParameter {
            name: ParameterName::parse(name)?,
            weight: Weight::DEFAULT,
            options: vec![ParameterOption {
                id: OptionId::from_uuid(Uuid::now_v7()),
                label: OptionLabel::parse("High")?,
            }],
            tags: BTreeSet::new(),
        },
        at(0)?,
    )?;
    store::parameters::insert_parameter(&f.db, &parameter).await?;
    Ok(parameter)
}

/// Gives `heap_id` a use of the team parameter at `weight`, stopped at `stopped_at` when given.
async fn use_parameter(
    f: &Fixture,
    heap_id: HeapId,
    parameter: &Parameter,
    weight: u8,
    stopped_at: Option<i64>,
) -> Result<()> {
    store::parameters::ensure_heap_use(&f.db, heap_id, parameter.id, at(1)?).await?;
    let heap_use = HeapUse {
        heap_id,
        parameter_id: parameter.id,
        weight: Weight::parse(weight.into())?,
        stopped_at: stopped_at.map(at).transpose()?,
    };
    store::parameters::update_heap_use(&f.db, &heap_use).await?;
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_parameters_of_more_heaps_than_one_chunk_are_each_heaps_own_view() -> Result<()> {
    // Arrange: own parameters in the first and last chunks, and a team parameter used by heaps of two chunks with
    // different weights, stopped in one.
    let f = team_with_heaps().await?;
    let (first, middle, last) = (f.heaps[0], f.heaps[HEAPS / 2], f.heaps[HEAPS - 1]);
    add_parameter(&f, ParameterOwner::Heap(first), "Area").await?;
    add_parameter(&f, ParameterOwner::Heap(last), "Size").await?;
    let tier = add_parameter(&f, ParameterOwner::Team(f.team), "Tier").await?;
    use_parameter(&f, first, &tier, 25, None).await?;
    use_parameter(&f, middle, &tier, 75, Some(2)).await?;
    let mut links = Vec::new();
    for (heap, name) in [(first, "Ops"), (middle, "Web")] {
        let tag = Tag::new(
            TagId::from_uuid(Uuid::now_v7()),
            TagOwner::Heap(heap),
            NewTag {
                name: TagName::parse(name)?,
                description: None,
                color: None,
            },
            TagColor::Blue,
            at(0)?,
        );
        store::tags::insert_tag(&f.db, &tag).await?;
        store::parameters::set_heap_links(&f.db, heap, tier.id, &BTreeSet::from([tag.id]), at(1)?).await?;
        links.push(tag.id);
    }

    // Act
    let read = store::parameters::list_parameters_of_heaps(&f.db, &f.heaps).await?;

    // Assert: each heap's entry is what reading that heap alone gives, and every other heap has an empty entry.
    expect_that!(read.len(), eq(HEAPS));
    for heap in [first, middle, last] {
        let alone = store::parameters::list_parameters(&f.db, heap).await?;
        expect_that!(read.get(&heap), some(eq(&alone)));
    }
    expect_that!(read.get(&first).map(Vec::len), some(eq(2)));
    let tier_in = |heap: &HeapId| read.get(heap).and_then(|p| p.iter().find(|p| p.id == tier.id));
    expect_that!(
        tier_in(&first).map(|p| p.heap_tags.clone()),
        some(eq(&BTreeSet::from([links[0]])))
    );
    expect_that!(
        tier_in(&first).map(|p| (p.weight.get(), p.archived_at)),
        some(eq((25, None)))
    );
    expect_that!(
        tier_in(&middle).map(|p| p.heap_tags.clone()),
        some(eq(&BTreeSet::from([links[1]])))
    );
    expect_that!(
        tier_in(&middle).map(|p| (p.weight.get(), p.archived_at)),
        some(eq((75, Some(at(2)?))))
    );
    expect_that!(read.get(&f.heaps[1]), some(is_empty()));
    Ok(())
}
