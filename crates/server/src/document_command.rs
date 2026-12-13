//! `upheap-server document remove-unused-images [--apply]`: lists the document images that no version of their item
//! names and that were uploaded more than a day ago, and with `--apply` deletes them. Without `--apply` it changes
//! nothing. An item keeps every uploaded image, so this is how an operator frees the space of images nobody sees, or
//! lets an item at its cap take new ones. It runs beside a server that has already migrated the database, so it
//! doesn't migrate (it stops when the database is behind this version) and doesn't listen. What it reports goes to
//! stdout; logs go to stderr.

use std::io::Write;
use std::process::ExitCode;

use domain::Duration;
use service::Services;
use tracing_subscriber::fmt::writer::BoxMakeWriter;

use crate::config::Config;

const USAGE: &str = "usage: upheap-server document remove-unused-images [--apply]";

/// Exit codes, as documented in operations.md (Removing unused document images). `0` is done, or nothing to remove.
const EXIT_UNEXPECTED: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_DATABASE_UNREACHABLE: u8 = 5;

/// Images uploaded more recently than this are never removed: an upload comes before the version that names it.
const OLDER_THAN: Duration = Duration::from_hours(24);

/// What the arguments after `document` ask for.
#[derive(Debug, PartialEq, Eq)]
enum DocumentCommand {
    RemoveUnusedImages { apply: bool },
}

/// Reads the arguments after `document`: `remove-unused-images` and maybe `--apply`. Anything else is a usage error.
fn parse_args(args: &[String]) -> Result<DocumentCommand, &'static str> {
    match args {
        [verb] if verb == "remove-unused-images" => Ok(DocumentCommand::RemoveUnusedImages { apply: false }),
        [verb, flag] if verb == "remove-unused-images" && flag == "--apply" => {
            Ok(DocumentCommand::RemoveUnusedImages { apply: true })
        }
        _ => Err(USAGE),
    }
}

/// Runs the command on the arguments after `document`, and returns the process's exit code.
pub async fn run(args: &[String]) -> ExitCode {
    let DocumentCommand::RemoveUnusedImages { apply } = match parse_args(args) {
        Ok(command) => command,
        Err(usage) => {
            eprintln!("{usage}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("invalid configuration: {error:#}");
            return ExitCode::from(EXIT_UNEXPECTED);
        }
    };
    crate::init_tracing(config.log_format, "warn", BoxMakeWriter::new(std::io::stderr));
    let db = match store::connect(&config.database_url, config.database_max_connections).await {
        Ok(db) => db,
        Err(error) => {
            eprintln!("can't connect to the database: {error}");
            return ExitCode::from(EXIT_DATABASE_UNREACHABLE);
        }
    };
    // The server migrates as it starts. Before it has, on this version, the tables this needs may not exist yet.
    match store::pending_migrations(&db).await {
        Ok(0) => {}
        Ok(_) => {
            eprintln!("The database isn't up to date for this version. Start the server on this version first.");
            return ExitCode::from(EXIT_UNEXPECTED);
        }
        Err(error) => {
            eprintln!("can't read the database's migrations: {error}");
            return ExitCode::from(EXIT_DATABASE_UNREACHABLE);
        }
    }
    let services = crate::build_services(&config, service::group_teams::GroupTeams::default(), db);
    let code = remove_unused_images(&services, apply, &mut std::io::stdout(), &mut std::io::stderr()).await;
    ExitCode::from(code)
}

/// Lists the unused images on `stdout`, deleting them when `apply`, and returns the exit code. An item's lines are
/// printed once its transaction is over, so a failure on a later item leaves the earlier ones printed.
async fn remove_unused_images(
    services: &Services,
    apply: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> u8 {
    let (mut items, mut images, mut bytes) = (0_usize, 0_usize, 0_u64);
    let mut written = Ok(());
    let result = services
        .remove_unused_document_images(OLDER_THAN, apply, |item| {
            items += 1;
            for image in &item.images {
                images += 1;
                bytes += image.bytes;
                if written.is_ok() {
                    written = writeln!(
                        stdout,
                        "{}/{}/{} {} {}",
                        item.team_slug, item.heap_slug, item.item_key, image.sha256, image.bytes
                    );
                }
            }
        })
        .await;
    let told = match result {
        Err(error) => writeln!(stderr, "can't remove unused images: {error}").map(|()| EXIT_UNEXPECTED),
        Ok(()) if images == 0 => writeln!(stdout, "No unused images older than 24 hours.").map(|()| 0),
        Ok(()) => {
            let what = format!(
                "{} ({bytes} bytes) from {}",
                counted(images, "image"),
                counted(items, "item")
            );
            if apply {
                writeln!(stdout, "Removed {what}.")
            } else {
                writeln!(stdout, "Would remove {what}. Run again with --apply to remove them.")
            }
            .map(|()| 0)
        }
    };
    written.and(told).unwrap_or(EXIT_UNEXPECTED)
}

/// `count` and `noun`, plural unless the count is one.
fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use domain::document::NewDocumentVersion;
    use domain::handle::Handle;
    use domain::item::{Kind, Need, NewItem, Title};
    use domain::text::Name;
    use domain::validation::Field;
    use domain::{ItemId, Timestamp};
    use googletest::prelude::*;
    use service::auth::Registration;
    use service::email_confirmation::Registered;
    use service::{ManualClock, Principal, Settings};

    use super::*;

    const PNG: [u8; 12] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    #[gtest]
    fn the_verb_alone_is_a_dry_run_and_with_apply_it_deletes() {
        expect_that!(
            parse_args(&args(&["remove-unused-images"])),
            ok(eq(&DocumentCommand::RemoveUnusedImages { apply: false }))
        );
        expect_that!(
            parse_args(&args(&["remove-unused-images", "--apply"])),
            ok(eq(&DocumentCommand::RemoveUnusedImages { apply: true }))
        );
    }

    #[gtest]
    fn everything_else_is_a_usage_error() {
        for words in [
            &[][..],
            &["frobnicate"],
            &["--apply"],
            &["remove-unused-images", "--force"],
            &["remove-unused-images", "--apply", "extra"],
            &["remove-unused-images", "extra"],
        ] {
            expect_that!(parse_args(&args(words)), err(eq(&USAGE)), "{words:?}");
        }
    }

    /// A server with the heap `ops/plans`, the item in it, and a person who may write to it.
    async fn item_in_ops_plans() -> anyhow::Result<(Services, Arc<ManualClock>, Principal, ItemId, String)> {
        let db = store::connect("sqlite::memory:", 1).await?;
        store::run_migrations(&db).await?;
        let start = Timestamp::from_millis(Duration::from_hours(10).as_millis()).expect("in range");
        let clock = Arc::new(ManualClock::new(start));
        let settings = Settings {
            allow_registration: true,
            ..Settings::default()
        };
        let services = Services::new(db, clock.clone(), settings);
        let Registered::SignedIn(grant) = services
            .register(Registration {
                email: "sam@example.com",
                username: "sam",
                display_name: "Sam",
                password: "correct horse battery",
            })
            .await?
        else {
            panic!("a server without mail signs the new account in");
        };
        let sam = Principal {
            user_id: grant.user.id,
            run: None,
            review: None,
            source: None,
        };
        let team = services
            .create_team(sam, Name::parse("Ops")?, Some(Handle::parse("ops", Field::Slug)?))
            .await?;
        let heap = services
            .create_heap(
                sam,
                team.team.id,
                Name::parse("Plans")?,
                Some(Handle::parse("plans", Field::Slug)?),
                None,
                None,
                None,
            )
            .await?;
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
        let item = services
            .create_item(sam, heap.heap.id, fields, Vec::new(), None)
            .await?;
        let key = item.item.key.to_string();
        Ok((services, clock, sam, item.item.id, key))
    }

    async fn run_command(services: &Services, apply: bool) -> (u8, String, String) {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let code = remove_unused_images(services, apply, &mut stdout, &mut stderr).await;
        (
            code,
            String::from_utf8(stdout).expect("utf-8"),
            String::from_utf8(stderr).expect("utf-8"),
        )
    }

    #[gtest]
    #[tokio::test]
    async fn a_dry_run_lists_the_unused_old_image_and_apply_removes_it() -> anyhow::Result<()> {
        // Arrange
        let (services, clock, sam, item_id, key) = item_in_ops_plans().await?;
        let (used, _) = services.upload_document_image(sam, item_id, PNG.to_vec()).await?;
        let mut other = PNG.to_vec();
        other.push(5);
        let (unused, _) = services.upload_document_image(sam, item_id, other.clone()).await?;
        services
            .publish_document(
                sam,
                item_id,
                NewDocumentVersion::parse("Plan", &format!("![]({used})"))?,
            )
            .await?;
        clock.advance(Duration::from_hours(25));

        // Act
        let dry = run_command(&services, false).await;
        let still_there = services.read_document_image(sam, item_id, unused.sha()).await;
        let applied = run_command(&services, true).await;
        let gone = services.read_document_image(sam, item_id, unused.sha()).await;
        let used_still = services.read_document_image(sam, item_id, used.sha()).await;
        let again = run_command(&services, true).await;

        // Assert
        let line = format!("ops/plans/{key} {} {}\n", unused.sha(), other.len());
        expect_that!(
            dry,
            eq(&(
                0,
                format!(
                    "{line}Would remove 1 image ({} bytes) from 1 item. Run again with --apply to remove them.\n",
                    other.len()
                ),
                String::new()
            ))
        );
        expect_that!(still_there, ok(anything()));
        expect_that!(
            applied,
            eq(&(
                0,
                format!("{line}Removed 1 image ({} bytes) from 1 item.\n", other.len()),
                String::new()
            ))
        );
        expect_that!(gone, err(anything()));
        expect_that!(used_still, ok(anything()));
        expect_that!(
            again,
            eq(&(0, "No unused images older than 24 hours.\n".to_owned(), String::new()))
        );
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn with_nothing_to_remove_it_says_so() -> anyhow::Result<()> {
        // Arrange: an unused image, but uploaded less than a day ago.
        let (services, clock, sam, item_id, _) = item_in_ops_plans().await?;
        let (address, _) = services.upload_document_image(sam, item_id, PNG.to_vec()).await?;
        clock.advance(Duration::from_hours(23));

        // Act
        let dry = run_command(&services, false).await;
        let applied = run_command(&services, true).await;

        // Assert
        let said = (0, "No unused images older than 24 hours.\n".to_owned(), String::new());
        expect_that!(dry, eq(&said));
        expect_that!(applied, eq(&said));
        expect_that!(
            services.read_document_image(sam, item_id, address.sha()).await,
            ok(anything())
        );
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn a_version_naming_an_image_removed_since_its_upload_is_refused_until_it_is_uploaded_again()
    -> anyhow::Result<()> {
        // Arrange: an image uploaded more than a day before the version that names it is published.
        let (services, clock, sam, item_id, _) = item_in_ops_plans().await?;
        let (address, _) = services.upload_document_image(sam, item_id, PNG.to_vec()).await?;
        clock.advance(Duration::from_hours(25));
        run_command(&services, true).await;
        let source = format!("![]({address})");

        // Act
        let refused = services
            .publish_document(sam, item_id, NewDocumentVersion::parse("Plan", &source)?)
            .await;
        services.upload_document_image(sam, item_id, PNG.to_vec()).await?;
        let published = services
            .publish_document(sam, item_id, NewDocumentVersion::parse("Plan", &source)?)
            .await;

        // Assert
        let missing = vec![address.to_string()];
        expect_that!(
            refused,
            err(matches_pattern!(service::ServiceError::Invalid(matches_pattern!(
                domain::ValidationError::MissingImages { missing: eq(&missing) }
            ))))
        );
        expect_that!(published, ok(anything()));
        expect_that!(services.list_documents(sam, item_id).await?.len(), eq(1));
        Ok(())
    }
}
