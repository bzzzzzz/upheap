//! Persistence for Upheap.
//!
//! Repository functions take any connection or transaction (`&impl ConnectionTrait`), so the service layer
//! decides transaction boundaries. Rows are converted to domain types here, and rows that break a domain rule
//! are rejected as [`StoreError::CorruptRow`] rather than passed on.

pub mod agent_heaps;
pub mod agents;
pub mod audit;
mod codes;
pub mod comments;
pub mod documents;
pub mod email_changes;
pub mod email_confirmations;
mod entities;
mod error;
pub mod figures;
pub mod heap_priorities;
pub mod heaps;
pub mod identities;
pub mod invite_links;
pub mod items;
pub mod jira_account;
pub mod jira_comments;
pub mod jira_links;
pub mod jira_outbox;
mod migration;
pub mod notifications;
pub mod oauth;
pub mod oidc_sign_ins;
pub mod parameters;
pub mod password_resets;
pub mod personal_tokens;
pub mod questions;
pub mod runs;
pub mod saved_views;
pub mod scim;
pub mod sessions;
pub mod sign_in_attempts;
pub mod steps;
pub mod tags;
pub mod team_add_blocks;
pub mod teams;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tick_jobs;
pub mod turns;
pub mod unconfirmed_accounts;
pub mod users;

use std::time::Duration;

use sea_orm::{ConnectOptions, Database};
pub use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::{IntoSchemaManagerConnection, MigratorTrait};

pub use error::StoreError;

/// Opens a connection pool for `url` (`sqlite://…`, `mysql://…` or `postgres://…`) that keeps at most
/// `max_connections` open. Doesn't run migrations. An in-memory SQLite database always keeps one connection.
pub async fn connect(url: &str, max_connections: u32) -> Result<DatabaseConnection, StoreError> {
    if url.contains(":memory:") {
        return connect_in_memory().await;
    }
    let mut options = pool_options(url);
    options.max_connections(max_connections);
    Database::connect(options).await.map_err(StoreError::from)
}

fn pool_options(url: &str) -> ConnectOptions {
    let mut options = ConnectOptions::new(url);
    options
        .sqlx_logging(false)
        .connect_timeout(Duration::from_secs(10))
        .acquire_timeout(Duration::from_secs(10));
    options
}

/// A fresh SQLite database in memory, for tests and trying the server out. It's a named database in shared-cache
/// mode, which lives while any connection to it is open. The pool may close its connection (sqlx does when a request
/// is cancelled mid-query) and open another, so a second connection that's never used holds the database open for
/// the rest of the process. The pool keeps to one connection, as shared-cache connections lock each other's tables.
async fn connect_in_memory() -> Result<DatabaseConnection, StoreError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let url = format!(
        "sqlite:file:upheap-memory-{}-{n}?mode=memory&cache=shared",
        std::process::id()
    );

    let mut anchor = pool_options(&url);
    anchor
        .min_connections(1)
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None);
    Box::leak(Box::new(Database::connect(anchor).await?));

    let mut options = pool_options(&url);
    options.min_connections(1).max_connections(1);
    Database::connect(options).await.map_err(StoreError::from)
}

/// Applies every pending migration and returns how many ran.
///
/// On Postgres the whole run is one transaction holding an advisory lock, so servers starting together apply
/// the migrations once: the others wait for the lock, then find nothing pending. The lock is transaction-scoped
/// rather than session-scoped because a pooler in transaction mode (Neon's PgBouncer) may hand each statement
/// outside a transaction to a different server connection. Postgres runs DDL inside transactions, so a failed
/// run leaves the schema as it was.
///
/// MySQL serialises runs the same way with a named lock ([`run_migrations_mysql`]), but its DDL commits as it goes,
/// so a failed run keeps the migrations before the one that failed. SQLite takes no lock: it runs one instance.
pub async fn run_migrations(db: &DatabaseConnection) -> Result<usize, StoreError> {
    match db.get_database_backend() {
        DbBackend::Postgres => {}
        DbBackend::MySql => return run_migrations_mysql(db).await,
        _ => return apply_pending_migrations(db).await,
    }
    let txn = db.begin().await?;
    tracing::info!("waiting for the migration lock");
    txn.execute_unprepared(&format!("SELECT pg_advisory_xact_lock({MIGRATION_LOCK_KEY})"))
        .await?;
    let applied = apply_pending_migrations(&txn).await?;
    txn.commit().await?;
    Ok(applied)
}

/// The Postgres advisory lock key that serialises migration runs. Any fixed number works, as long as nothing else
/// in the database uses it; this one is "upheap" in ASCII.
const MIGRATION_LOCK_KEY: i64 = 0x7570_6865_6170;

/// The MySQL named lock that serialises migration runs. Lock names are global to the MySQL server, so the name
/// carries a hash of the database's name: two Upheap databases on one server don't wait for each other. The hash
/// keeps it under MySQL's 64-character limit whatever the database is called.
const MYSQL_MIGRATION_LOCK: &str = "CONCAT('upheap_migrations_', LEFT(SHA2(DATABASE(), 256), 40))";

/// How long a server waits for another one's migrations on MySQL before it gives up and exits. Migrations take
/// seconds; a wait past the ~60 s an orchestrator's startup probe allows would be cut short anyway, and the
/// connect deadline spends that time only when the database didn't answer.
const MYSQL_MIGRATION_LOCK_WAIT_SECS: u32 = 30;

/// Applies pending migrations on MySQL while holding a named lock (`GET_LOCK`), so servers starting together apply
/// each migration once: the others wait, then find nothing pending.
///
/// A named lock belongs to the session that took it, so the lock, the migrations and the release all run on one
/// connection. A transaction is the way to keep one connection from the pool, and no more: the first statement
/// after the lock creates the migrations table if it's missing, and DDL ends the transaction, so every write of the
/// run commits as it goes and is in before the lock is released. The commit only hands the connection back. A
/// server that dies holding the lock loses its connection, and MySQL frees the lock with it.
async fn run_migrations_mysql(db: &DatabaseConnection) -> Result<usize, StoreError> {
    let txn = db.begin().await?;
    tracing::info!("waiting for the migration lock");
    let got = txn
        .query_one_raw(Statement::from_string(
            DbBackend::MySql,
            format!("SELECT GET_LOCK({MYSQL_MIGRATION_LOCK}, {MYSQL_MIGRATION_LOCK_WAIT_SECS})"),
        ))
        .await?
        .map(|row| row.try_get_by_index::<Option<i64>>(0))
        .transpose()?
        .flatten();
    match got {
        Some(1) => {}
        Some(_) => {
            return Err(sea_orm::DbErr::Custom(format!(
                "waited {MYSQL_MIGRATION_LOCK_WAIT_SECS} s for the MySQL migration lock, which another server \
                 holds while it migrates the same database"
            ))
            .into());
        }
        None => {
            return Err(
                sea_orm::DbErr::Custom("MySQL refused the migration lock (GET_LOCK returned NULL)".into()).into(),
            );
        }
    }
    // Released on failure too: the connection goes back to the pool, and would keep the lock from other servers.
    let applied = apply_pending_migrations(&txn).await;
    let released = txn
        .execute_unprepared(&format!("DO RELEASE_LOCK({MYSQL_MIGRATION_LOCK})"))
        .await;
    let applied = applied?;
    released?;
    txn.commit().await?;
    Ok(applied)
}

async fn apply_pending_migrations<'c, C>(db: &'c C) -> Result<usize, StoreError>
where
    C: ConnectionTrait,
    &'c C: IntoSchemaManagerConnection<'c>,
{
    let pending = migration::Migrator::get_pending_migrations(db).await?.len();
    tracing::info!(pending, "applying migrations");
    migration::Migrator::up(db, None).await?;
    tracing::info!(applied = pending, "migrations applied");
    Ok(pending)
}

/// How many migrations the database hasn't had yet. For a command that runs beside the server, which migrates, and
/// must not work on a schema older than its own.
pub async fn pending_migrations(db: &DatabaseConnection) -> Result<usize, StoreError> {
    Ok(migration::Migrator::get_pending_migrations(db).await?.len())
}

/// Checks that the database answers.
pub async fn ping(db: &DatabaseConnection) -> Result<(), StoreError> {
    db.ping().await.map_err(StoreError::from)
}
