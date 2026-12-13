//! Takes back every open turn with no recorded opener, so each open turn has a holder. The statement is a guard: no
//! code has written an open turn without an opener (every turn is opened by someone, and the table started empty), so
//! it should change nothing. A turn taken back is ended as `taken_back` with nobody as the one who ended it, and its
//! watch is cleared, as ending a turn does. Runs and questions are not touched and no audit entry is written.

use std::time::{SystemTime, UNIX_EPOCH};

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| DbErr::Migration(format!("the clock is before 1970: {error}")))?
            .as_millis();
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "UPDATE item_turns SET ended_at = {now}, end_kind = 'taken_back', ended_by = NULL, \
                 watch_url = NULL, watch_since = NULL \
                 WHERE ended_at IS NULL AND opened_by IS NULL"
            ))
            .await?;
        Ok(())
    }
}
