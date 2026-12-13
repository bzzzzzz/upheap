//! Finding and deleting the document images no version names.
//!
//! Runs on in-memory SQLite, or on MySQL or Postgres with `TEST_DATABASE_URL` set.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use domain::document::{Document, DocumentNumber, DocumentVersion, VersionNumber};
use domain::document_image::{ImageAddress, ImageType};
use domain::handle::{Handle, ItemKey};
use domain::heap::{Heap, HeapPolicy};
use domain::item::{Item, Kind, Need, NewItem, Title};
use domain::team::Team;
use domain::text::Name;
use domain::user::{DisplayName, Email, User};
use domain::validation::Field;
use domain::{DocumentId, DocumentVersionId, HeapId, ItemId, TeamId, Timestamp, UserId, Version};
use googletest::prelude::*;
use store::DatabaseConnection;
use store::documents::UnusedImage;
use uuid::Uuid;

const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn at(millis: i64) -> Result<Timestamp> {
    Timestamp::from_millis(millis).context("in range")
}

/// A database with a user and two items, A and B, in one heap.
async fn two_items() -> Result<(DatabaseConnection, ItemId, ItemId, UserId)> {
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
    let heap = Heap {
        id: HeapId::from_uuid(Uuid::now_v7()),
        team_id: team.id,
        slug: Handle::parse("heap", Field::Slug)?,
        name: Name::parse("Heap")?,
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
    let mut ids = Vec::new();
    for key in ["k3x9a", "m4y8b"] {
        let fields = NewItem {
            kind: Kind::Note,
            title: Title::parse("Rotate the certs")?,
            description: None,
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
        let item = Item::new(
            ItemId::from_uuid(Uuid::now_v7()),
            heap.id,
            ItemKey::parse(key)?,
            fields,
            user.id,
            at(0)?,
        );
        store::items::insert_item(&db, &item).await?;
        ids.push(item.id);
    }
    Ok((db, ids[0], ids[1], user.id))
}

/// An image of `item_id` with `len` bytes, made `created_at` milliseconds in, under the address of `name`'s bytes.
async fn image(db: &DatabaseConnection, item_id: ItemId, name: &str, len: usize, created_at: i64) -> Result<String> {
    let address = ImageAddress::from_bytes(name.as_bytes());
    let mut bytes = PNG.to_vec();
    bytes.resize(len, 0);
    store::documents::insert_image(
        db,
        Uuid::now_v7(),
        item_id,
        &address,
        ImageType::Png,
        bytes,
        at(created_at)?,
    )
    .await?;
    Ok(address.sha().to_owned())
}

/// A new document of the item with one version per source, in order.
async fn document(
    db: &DatabaseConnection,
    item_id: ItemId,
    number: u32,
    author: UserId,
    sources: &[&str],
) -> Result<()> {
    let document = Document {
        id: DocumentId::from_uuid(Uuid::now_v7()),
        item_id,
        number: DocumentNumber::new(number).context("positive")?,
    };
    store::documents::insert_document(db, &document).await?;
    for (index, source) in sources.iter().enumerate() {
        let version = DocumentVersion {
            id: DocumentVersionId::from_uuid(Uuid::now_v7()),
            document_id: document.id,
            number: VersionNumber::new(u32::try_from(index)? + 1).context("positive")?,
            title: Title::parse("Plan")?,
            created_by: author,
            created_at: at(0)?,
            run_id: None,
        };
        store::documents::insert_version(db, &version, source, &[]).await?;
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_image_a_version_names_is_not_listed_however_old_the_version() -> Result<()> {
    // Arrange
    let (db, item, _, author) = two_items().await?;
    let old_only = image(&db, item, "old", 20, 1).await?;
    let latest = image(&db, item, "latest", 20, 1).await?;
    let source_1 = format!("![](image:{old_only})");
    let source_2 = format!("![](image:{latest})");
    document(&db, item, 1, author, &[&source_1, &source_2]).await?;

    // Act
    let unused = store::documents::list_unused_images_locking(&db, item, at(1000)?).await?;

    // Assert
    expect_that!(unused, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unused_old_image_is_listed_with_its_length_and_deleting_it_leaves_the_used_ones() -> Result<()> {
    // Arrange
    let (db, item, _, author) = two_items().await?;
    let used = image(&db, item, "used", 30, 1).await?;
    let unused = image(&db, item, "unused", 25, 1).await?;
    let source = format!("![](image:{used})");
    document(&db, item, 1, author, &[&source]).await?;

    // Act
    let listed = store::documents::list_unused_images_locking(&db, item, at(1000)?).await?;
    let ids: Vec<_> = listed.iter().map(|image| image.id).collect();
    store::documents::delete_images(&db, &ids).await?;

    // Assert
    expect_that!(
        listed,
        elements_are![matches_pattern!(UnusedImage {
            sha256: eq(&unused),
            bytes: eq(&25),
            ..
        })]
    );
    expect_that!(store::documents::find_image(&db, item, &unused).await?, none());
    expect_that!(store::documents::find_image(&db, item, &used).await?, some(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unused_image_made_after_the_cutoff_is_not_listed() -> Result<()> {
    // Arrange
    let (db, item, _, _) = two_items().await?;
    image(&db, item, "fresh", 20, 1000).await?;

    // Act
    let listed = store::documents::list_unused_images_locking(&db, item, at(1000)?).await?;

    // Assert
    expect_that!(listed, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_image_another_item_names_is_unused_in_this_one() -> Result<()> {
    // Arrange
    let (db, a, b, author) = two_items().await?;
    let in_a = image(&db, a, "shared", 20, 1).await?;
    let in_b = image(&db, b, "shared", 20, 1).await?;
    let source = format!("![](image:{in_a})");
    document(&db, a, 1, author, &[&source]).await?;

    // Act
    let for_a = store::documents::list_unused_images_locking(&db, a, at(1000)?).await?;
    let for_b = store::documents::list_unused_images_locking(&db, b, at(1000)?).await?;

    // Assert
    expect_that!(in_a, eq(&in_b));
    expect_that!(for_a, is_empty());
    expect_that!(
        for_b,
        elements_are![matches_pattern!(UnusedImage { sha256: eq(&in_b), .. })]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn only_items_with_an_image_older_than_the_cutoff_are_listed() -> Result<()> {
    // Arrange
    let (db, a, b, _) = two_items().await?;
    image(&db, a, "old", 20, 1).await?;
    image(&db, b, "fresh", 20, 1000).await?;

    // Act
    let items = store::documents::list_items_with_images_before(&db, at(1000)?).await?;

    // Assert
    expect_that!(items, elements_are![eq(&a)]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_old_image_uploaded_again_is_not_listed_and_keeps_its_bytes() -> Result<()> {
    // Arrange
    let (db, item, _, _) = two_items().await?;
    let again = image(&db, item, "again", 20, 1).await?;
    let once = image(&db, item, "once", 20, 1).await?;

    // Act
    image(&db, item, "again", 30, 2000).await?;
    let listed = store::documents::list_unused_images_locking(&db, item, at(1000)?).await?;
    let kept = store::documents::find_image(&db, item, &again).await?;

    // Assert
    expect_that!(
        listed,
        elements_are![matches_pattern!(UnusedImage { sha256: eq(&once), .. })]
    );
    expect_that!(kept.map(|(_, bytes)| bytes.len()), some(eq(20)));
    Ok(())
}
