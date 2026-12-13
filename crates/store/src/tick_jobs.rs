//! The leases of the scheduled tick's jobs: one row per job, inserted by the migration that adds the job.

use domain::{Duration, Timestamp};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};

use crate::StoreError;
use crate::entities::tick_jobs;

/// Takes the lease on `name` for `lease` from `now`, if no one holds it at `now`. Returns whether it did: `false` means
/// another run holds the lease.
pub async fn take_lease(
    db: &impl ConnectionTrait,
    name: &str,
    now: Timestamp,
    lease: Duration,
) -> Result<bool, StoreError> {
    let result = tick_jobs::Entity::update_many()
        .col_expr(
            tick_jobs::Column::LeasedUntil,
            now.as_millis().saturating_add(lease.as_millis()).into(),
        )
        .filter(tick_jobs::Column::Name.eq(name))
        .filter(tick_jobs::Column::LeasedUntil.lt(now.as_millis()))
        .exec(db)
        .await?;
    Ok(result.rows_affected == 1)
}

/// Ends the lease on `name`, so the next tick can take it.
pub async fn release_lease(db: &impl ConnectionTrait, name: &str) -> Result<(), StoreError> {
    tick_jobs::Entity::update_many()
        .col_expr(tick_jobs::Column::LeasedUntil, 0_i64.into())
        .filter(tick_jobs::Column::Name.eq(name))
        .exec(db)
        .await?;
    Ok(())
}
