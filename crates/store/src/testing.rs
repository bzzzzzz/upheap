//! Test databases for the store and API test suites. Only built with the `testing` feature.
//!
//! The suites run on in-memory SQLite by default. Set `TEST_DATABASE_URL` to a MySQL or Postgres server URL
//! without a database name (`mysql://root:root@127.0.0.1:3306`, `postgres://postgres:postgres@127.0.0.1:5432`) to
//! run them there instead: each call then creates its own database on that server, so tests stay independent
//! and can run in parallel.
//!
//! Each of those databases is a copy of a template database, `upheap_test_template`, that the first call in a
//! process migrates (and the next processes only bring up to date). Running every migration for every test made
//! the MySQL suite take 40 minutes. Postgres copies the template with `CREATE DATABASE ... TEMPLATE`; MySQL has no
//! such statement, so it replays the template's `CREATE TABLE` statements and copies each table's rows.

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use tokio::sync::OnceCell;
use uuid::Uuid;

use crate::{DatabaseConnection, StoreError};

/// The environment variable that points the test suites at a MySQL or Postgres server.
pub const TEST_DATABASE_URL: &str = "TEST_DATABASE_URL";

/// Opens a new, empty test database with every migration applied.
///
/// # Errors
///
/// Fails if the server can't be reached, the database can't be created, or a migration fails.
pub async fn fresh_database() -> Result<DatabaseConnection, StoreError> {
    match std::env::var(TEST_DATABASE_URL) {
        Ok(server) if !server.is_empty() => copy_of_template(server.trim_end_matches('/')).await,
        _ => {
            let db = crate::connect("sqlite::memory:", 1).await?;
            crate::run_migrations(&db).await?;
            Ok(db)
        }
    }
}

/// Opens a new, empty test database with only the first `migrations` migrations applied, for testing a later
/// migration on data written before it. [`crate::run_migrations`] applies the rest.
///
/// # Errors
///
/// As [`fresh_database`].
pub async fn database_before_migration(migrations: u32) -> Result<DatabaseConnection, StoreError> {
    let db = match std::env::var(TEST_DATABASE_URL) {
        Ok(server) if !server.is_empty() => empty_server_database(server.trim_end_matches('/')).await?,
        _ => crate::connect("sqlite::memory:", 1).await?,
    };
    crate::migration::Migrator::up(&db, Some(migrations)).await?;
    Ok(db)
}

/// How many migrations there are, so a test can check a run applied them all.
pub fn migration_count() -> usize {
    crate::migration::Migrator::migrations().len()
}

/// Connections each test database keeps at most: enough for the tests that race several requests. Pools open
/// connections only as they're needed, so most tests use one or two.
const TEST_POOL_SIZE: u32 = 10;

/// The template database every test database is copied from.
const TEMPLATE: &str = "upheap_test_template";

/// Held on the server while a process creates or migrates the template, so processes running in parallel don't
/// both create it. On Postgres, a copy holds it shared: Postgres refuses to copy a template someone is connected to.
const POSTGRES_TEMPLATE_LOCK_KEY: i64 = 0x7570_7465_6d70;
const MYSQL_TEMPLATE_LOCK: &str = "upheap_test_template";
const MYSQL_TEMPLATE_LOCK_WAIT_SECS: u32 = 600;

const MYSQL_CREATE: &str = "CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci";

/// What a process learns about the template once: on MySQL, each base table's name and `CREATE TABLE` statement.
/// Empty on Postgres.
static TEMPLATE_TABLES: OnceCell<Vec<(String, String)>> = OnceCell::const_new();

/// Creates `upheap_test_<uuid>` on `server` (MySQL or Postgres), empty, and connects to it.
///
/// The databases are left behind when the test ends; the server is expected to be a throwaway container.
async fn empty_server_database(server: &str) -> Result<DatabaseConnection, StoreError> {
    let name = format!("upheap_test_{}", Uuid::now_v7().simple());
    let create = if server.starts_with("mysql:") {
        format!("CREATE DATABASE `{name}` {MYSQL_CREATE}")
    } else {
        format!("CREATE DATABASE \"{name}\"")
    };
    let admin = crate::connect(server, 1).await?;
    admin.execute_unprepared(&create).await?;
    admin.close().await?;
    crate::connect(&format!("{server}/{name}"), TEST_POOL_SIZE).await
}

/// Creates `upheap_test_<uuid>` on `server` as a copy of the migrated template, and connects to it.
async fn copy_of_template(server: &str) -> Result<DatabaseConnection, StoreError> {
    let tables = TEMPLATE_TABLES
        .get_or_try_init(|| Box::pin(ensure_template(server)))
        .await?;
    let name = format!("upheap_test_{}", Uuid::now_v7().simple());
    let admin = crate::connect(server, 1).await?;
    if server.starts_with("mysql:") {
        admin
            .execute_unprepared(&format!("CREATE DATABASE `{name}` {MYSQL_CREATE}"))
            .await?;
        admin.close().await?;
        let copy = crate::connect(&format!("{server}/{name}"), 1).await?;
        copy.execute_unprepared("SET FOREIGN_KEY_CHECKS = 0").await?;
        for (_, create_table) in tables {
            copy.execute_unprepared(create_table).await?;
        }
        for (table, _) in tables {
            copy.execute_unprepared(&format!("INSERT INTO `{table}` SELECT * FROM `{TEMPLATE}`.`{table}`"))
                .await?;
        }
        copy.close().await?;
    } else {
        admin
            .execute_unprepared(&format!("SELECT pg_advisory_lock_shared({POSTGRES_TEMPLATE_LOCK_KEY})"))
            .await?;
        let created = admin
            .execute_unprepared(&format!("CREATE DATABASE \"{name}\" TEMPLATE {TEMPLATE}"))
            .await;
        // Released before the error is returned, as in `ensure_template`.
        admin
            .execute_unprepared(&format!(
                "SELECT pg_advisory_unlock_shared({POSTGRES_TEMPLATE_LOCK_KEY})"
            ))
            .await?;
        created?;
        admin.close().await?;
    }
    crate::connect(&format!("{server}/{name}"), TEST_POOL_SIZE).await
}

/// Brings the template up to date under the server-wide lock, creating it first if it doesn't exist.
async fn ensure_template(server: &str) -> Result<Vec<(String, String)>, StoreError> {
    let mysql = server.starts_with("mysql:");
    let admin = crate::connect(server, 1).await?;
    if mysql {
        let got = query_i64(
            &admin,
            DbBackend::MySql,
            &format!("SELECT GET_LOCK('{MYSQL_TEMPLATE_LOCK}', {MYSQL_TEMPLATE_LOCK_WAIT_SECS})"),
        )
        .await?;
        if got != Some(1) {
            return Err(sea_orm::DbErr::Custom(format!(
                "waited {MYSQL_TEMPLATE_LOCK_WAIT_SECS} s for the test template lock (GET_LOCK returned {got:?})"
            ))
            .into());
        }
    } else {
        admin
            .execute_unprepared(&format!("SELECT pg_advisory_lock({POSTGRES_TEMPLATE_LOCK_KEY})"))
            .await?;
    }
    let ensured = migrate_template(&admin, server, mysql).await;
    // Released on failure too, and before the error is returned: closing the connection would release it as well.
    let released = if mysql {
        admin
            .execute_unprepared(&format!("DO RELEASE_LOCK('{MYSQL_TEMPLATE_LOCK}')"))
            .await
    } else {
        admin
            .execute_unprepared(&format!("SELECT pg_advisory_unlock({POSTGRES_TEMPLATE_LOCK_KEY})"))
            .await
    };
    let tables = ensured?;
    released?;
    admin.close().await?;
    Ok(tables)
}

/// Creates the template if it's missing, applies the pending migrations and, on MySQL, returns its tables.
async fn migrate_template(
    admin: &DatabaseConnection,
    server: &str,
    mysql: bool,
) -> Result<Vec<(String, String)>, StoreError> {
    if mysql {
        admin
            .execute_unprepared(&format!("CREATE DATABASE IF NOT EXISTS `{TEMPLATE}` {MYSQL_CREATE}"))
            .await?;
    } else {
        let exists = admin
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT 1 FROM pg_database WHERE datname = '{TEMPLATE}'"),
            ))
            .await?
            .is_some();
        if !exists {
            admin
                .execute_unprepared(&format!("CREATE DATABASE \"{TEMPLATE}\""))
                .await?;
        }
    }
    let template = crate::connect(&format!("{server}/{TEMPLATE}"), 1).await?;
    let migrated = crate::run_migrations(&template).await;
    template.close().await?;
    migrated?;
    if !mysql {
        return Ok(Vec::new());
    }

    let rows = admin
        .query_all_raw(Statement::from_string(
            DbBackend::MySql,
            format!(
                "SELECT TABLE_NAME FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = '{TEMPLATE}' AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME"
            ),
        ))
        .await?;
    let mut tables = Vec::new();
    for row in rows {
        let table: String = row.try_get_by_index(0)?;
        let create = admin
            .query_one_raw(Statement::from_string(
                DbBackend::MySql,
                format!("SHOW CREATE TABLE `{TEMPLATE}`.`{table}`"),
            ))
            .await?
            .ok_or_else(|| sea_orm::DbErr::Custom(format!("SHOW CREATE TABLE returned no row for {table}")))?;
        tables.push((table, create.try_get_by_index(1)?));
    }
    Ok(tables)
}

async fn query_i64(db: &DatabaseConnection, backend: DbBackend, sql: &str) -> Result<Option<i64>, StoreError> {
    let row = db
        .query_one_raw(Statement::from_string(backend, sql.to_owned()))
        .await?;
    Ok(row
        .map(|row| row.try_get_by_index::<Option<i64>>(0))
        .transpose()?
        .flatten())
}
// Temporary: makes this PR run the MySQL and Postgres jobs once. Reverted before review.
