//! The Agents page's history of the runs that ended as reached, built from runs and turns, not the audit log.

use std::collections::HashMap;

use domain::heap::Heap;
use domain::item::Item;
use domain::run::{Run, RunEnded};
use domain::team::Team;
use domain::turn::Goal;
use domain::{Duration, HeapId, ItemId};

pub use store::runs::ReachedCursor;

use crate::{Principal, ServiceError, Services};

/// How many runs a page of the history holds.
pub const RESULTS_PAGE_SIZE: u64 = 50;

/// How far back the history goes.
pub const RESULTS_DAYS: i64 = 30;

/// One run that ended as reached, with the item it was on.
#[derive(Debug)]
pub struct ResultRow {
    pub run: Run,
    /// How the run ended.
    pub ended: RunEnded,
    /// The goal of the run's turn.
    pub goal: Goal,
    pub item: Item,
    pub heap: Heap,
    pub team: Team,
}

/// One page of the history.
#[derive(Debug)]
pub struct ResultsPage {
    /// Newest first.
    pub rows: Vec<ResultRow>,
    /// Where the next page starts, or `None` on the last page.
    pub next: Option<ReachedCursor>,
}

impl Services {
    /// The runs that ended as reached in the last [`RESULTS_DAYS`] days, on turns the caller opened, on the items of
    /// the caller's active heaps, newest first, [`RESULTS_PAGE_SIZE`] a page, starting after `after`. Any member may
    /// ask; nobody sees a heap outside their teams.
    pub async fn list_results(
        &self,
        principal: Principal,
        after: Option<ReachedCursor>,
    ) -> Result<ResultsPage, ServiceError> {
        self.list_results_paged(principal, after, RESULTS_PAGE_SIZE).await
    }

    /// [`list_results`](Self::list_results) with `page_size` runs a page in place of [`RESULTS_PAGE_SIZE`], so paging
    /// can be tested without a page of runs.
    pub async fn list_results_paged(
        &self,
        principal: Principal,
        after: Option<ReachedCursor>,
        page_size: u64,
    ) -> Result<ResultsPage, ServiceError> {
        let viewable = self.list_viewable_heaps(principal).await?;
        let heap_ids: Vec<HeapId> = viewable.iter().map(|viewable| viewable.heap.id).collect();
        let since = self
            .now()
            .checked_sub(Duration::from_days(RESULTS_DAYS))
            .ok_or(domain::ValidationError::TimestampOutOfRange)?;
        // One extra run tells whether another page follows.
        let mut found = store::runs::list_reached_runs_in_heaps(
            &self.db,
            &heap_ids,
            principal.user_id,
            since,
            after,
            page_size + 1,
        )
        .await?;
        let has_more = found.len() as u64 > page_size;
        found.truncate(usize::try_from(page_size).unwrap_or(usize::MAX));
        let next = has_more
            .then(|| {
                found.last().map(|(run, ended, _)| ReachedCursor {
                    ended_at: ended.at,
                    id: run.id,
                })
            })
            .flatten();
        let item_ids: Vec<ItemId> = found.iter().map(|(run, ..)| run.item_id).collect();
        let items: HashMap<ItemId, Item> = store::items::list_items_by_ids(&self.db, &item_ids)
            .await?
            .into_iter()
            .map(|item| (item.id, item))
            .collect();
        let rows = found
            .into_iter()
            .filter_map(|(run, ended, goal)| {
                let item = items.get(&run.item_id)?.clone();
                let viewable = viewable.iter().find(|viewable| viewable.heap.id == item.heap_id)?;
                Some(ResultRow {
                    run,
                    ended,
                    goal,
                    item,
                    heap: viewable.heap.clone(),
                    team: viewable.team.clone(),
                })
            })
            .collect();
        Ok(ResultsPage { rows, next })
    }
}
