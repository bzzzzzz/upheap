//! Moving an item to another heap, of its team or another (architecture.md, Handles, Cycle detection and locking,
//! Audit log).

use std::collections::{HashMap, HashSet};

use domain::audit::AuditAction;
use domain::heap::Heap;
use domain::item::{ItemError, Kind};
use domain::item_move::carry_over;
use domain::permission::Permission;
use domain::run::{RunError, RunForbidden};
use domain::turn::{TakeBackWhy, Turn};
use domain::{HeapId, ItemId, Timestamp, TurnId, Version};
use store::{StoreError, TransactionTrait};

use crate::access::{authorize_heap, ensure_active, ensure_not_held, find_item_locking_in};
use crate::agent_heaps::{holder_takes_work_from, with_made_heaps};
use crate::audit::{diff_moved, diff_moved_in, diff_moved_out};
use crate::items::{ItemChildren, ItemView, build_item_view, ensure_tags_in_use, new_item_key};
use crate::{Principal, ServiceError, Services};

/// What [`Services::move_item`] did, with the item as it is now.
#[derive(Debug)]
pub enum MoveOutcome {
    /// The item moved to the target heap.
    Moved(ItemView),
    /// The item was in the target heap already, and nothing changed.
    AlreadyThere(ItemView),
}

impl MoveOutcome {
    /// The item as it is now, whichever happened.
    pub fn into_view(self) -> ItemView {
        match self {
            Self::Moved(view) | Self::AlreadyThere(view) => view,
        }
    }
}

impl Services {
    /// Moves the item to `to_heap`, a heap the caller may edit items in, of the item's team or another, if the item is
    /// still at version `expected`. It keeps its context, steps, questions, comments, turn, runs and history. It keeps
    /// its key unless the target heap has an item with it, and then gets a new one. Its tags and values carry over
    /// where the target heap has a tag of the same name, or a parameter in use and an option in use of the same names
    /// ([`domain::item_move::carry_over`]); the rest are dropped. It stays in its state, and a blocked item stays
    /// blocked with nobody picked. Items of the heap it leaves that waited for it stay blocked by it, and wait for
    /// the person, as their blocker is gone ([`domain::item::Item::blocker_gone`]); if it comes back, it holds them
    /// again.
    ///
    /// A move within the team records one `item_moved` entry, in the target heap. A move to another team records two,
    /// each in the team's own log and none copied: in the source heap that the item left, with its title so that log
    /// keeps naming it, and in the target heap that it came from another team, with nothing of the source team's.
    /// The item's open turn stays when its person may edit items in the target heap and their agent takes work from it
    /// (a turn with a live run stays regardless, and is taken back when the run ends), and is taken back, in the source
    /// heap's log, otherwise. The heaps made from the item, and down from them, can leave a person's agent heaps with
    /// it: the open turns there whose person's agent no longer takes work from their heap are taken back too, in their
    /// heap's log, except those with a live run, which are taken back when the run ends.
    ///
    /// Moving an item to the heap it is in changes nothing: it succeeds, after the version check, without an entry, and
    /// answers [`MoveOutcome::AlreadyThere`].
    ///
    /// Fails with [`ServiceError::MoveTargetNotFound`] when `to_heap` is missing or in a team the caller isn't in,
    /// with [`ServiceError::HeapArchived`] when either heap is archived, with [`ItemError::Closed`] for a closed item,
    /// and with [`ServiceError::NoteHasHeaps`] for a note that heaps were made from, archived ones included, moved to
    /// another team. A run may not
    /// move items.
    pub async fn move_item(
        &self,
        principal: Principal,
        item_id: ItemId,
        to_heap: HeapId,
        expected: Version,
    ) -> Result<MoveOutcome, ServiceError> {
        if principal.run.is_some() {
            return Err(RunError::Forbidden(RunForbidden::Person).into());
        }
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let current = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let from_heap = current.heap_id;
        authorize_heap(&txn, principal, from_heap, Permission::EditItems).await?;
        if to_heap == from_heap {
            if current.version != expected {
                return Err(ServiceError::VersionConflict {
                    expected,
                    current: current.version,
                });
            }
            drop(txn);
            return self.find_item(principal, item_id).await.map(MoveOutcome::AlreadyThere);
        }
        // A heap that is missing and one in a team the caller isn't in get the same error, so IDs can't be probed.
        let target_access = match authorize_heap(&txn, principal, to_heap, Permission::EditItems).await {
            Err(ServiceError::NotFound) => return Err(ServiceError::MoveTargetNotFound { heap_id: to_heap }),
            other => other?,
        };

        // Both heap locks first, with the heaps made from the item and below them (whose turns the move can take
        // back), all in heap ID order as `claim_run` takes them, so a move can't wait for a claim or another move that
        // waits for it. Every read after them sees what committed while this waited.
        let below = heaps_below(&txn, item_id).await?;
        let mut order: Vec<HeapId> = below.iter().copied().chain([from_heap, to_heap]).collect();
        order.sort();
        order.dedup();
        let mut locked: HashMap<HeapId, Heap> = HashMap::new();
        for id in order {
            if let Some(heap) = store::heaps::lock_heap(&txn, id).await? {
                locked.insert(id, heap);
            }
        }
        let source = locked.get(&from_heap).cloned().ok_or(ServiceError::NotFound)?;
        let target = locked.get(&to_heap).cloned().ok_or(ServiceError::NotFound)?;
        ensure_not_held(&txn, principal, &current).await?;

        let item = find_item_locking_in(&txn, item_id, from_heap, expected).await?;
        if item.version != expected {
            return Err(ServiceError::VersionConflict {
                expected,
                current: item.version,
            });
        }
        ensure_active(&source)?;
        ensure_active(&target)?;
        if item.is_closed() {
            return Err(ItemError::Closed { item_id }.into());
        }
        let across_teams = target.team_id != source.team_id;
        if across_teams
            && item.kind == Kind::Note
            && !store::heaps::list_heaps_made_from(&txn, &[item_id]).await?.is_empty()
        {
            return Err(ServiceError::NoteHasHeaps { item_id });
        }

        let source_tags = store::tags::list_tags(&txn, from_heap).await?;
        let source_parameters = store::parameters::list_parameters_locking(&txn, from_heap).await?;
        let target_tags = store::tags::list_tags(&txn, to_heap).await?;
        let target_parameters = store::parameters::list_parameters_locking(&txn, to_heap).await?;
        let carried = carry_over(
            &item.tags,
            &item.parameters,
            (&source_tags, &source_parameters),
            (&target_tags, &target_parameters),
        );

        ensure_tags_in_use(&txn, &carried.tags).await?;

        let now = self.now();
        self.take_back_unfit_turn(&txn, &source, &target, principal, item_id, now)
            .await?;
        let key = if store::items::is_key_taken(&txn, to_heap, item.key).await? {
            new_item_key(&txn, &*self.random, to_heap).await?
        } else {
            item.key
        };

        let moved = item.moved_to(to_heap, key, carried.tags, carried.parameters);
        let saved =
            store::items::update_item(&txn, &moved, expected, now)
                .await?
                .ok_or(ServiceError::VersionConflict {
                    expected,
                    current: expected.next(),
                })?;
        store::items::insert_former_handle(&txn, item_id, from_heap, item.key, now).await?;
        self.take_back_turns_in_made_heaps(&txn, principal, item_id, &mut locked, now)
            .await?;
        // Recorded in the heap the item is in after the write, so its history reads by entity across the team's heaps.
        // A move to another team also leaves an entry in the heap it left, for that team's log.
        if across_teams {
            let left = self.item_audit_entry(
                &source,
                principal,
                AuditAction::ItemMoved,
                &saved,
                diff_moved_out(&item),
                now,
            );
            store::audit::insert_audit_entry(&txn, &left).await?;
        }
        let diff = if across_teams {
            diff_moved_in(&saved)
        } else {
            diff_moved(&item, &saved)
        };
        let entry = self.item_audit_entry(&target, principal, AuditAction::ItemMoved, &saved, diff, now);
        store::audit::insert_audit_entry(&txn, &entry).await?;
        let children = ItemChildren::read_locking(&txn, saved.id).await?;
        let view = build_item_view(&txn, &target, &target_access.membership, saved, children, now).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            item_id = %item_id,
            from_heap_id = %from_heap,
            to_heap_id = %to_heap,
            user_id = %principal.user_id,
            across_teams,
            key_changed = key != item.key,
            tags_dropped = carried.tags_dropped,
            values_dropped = carried.values_dropped,
            "item moved"
        );
        Ok(MoveOutcome::Moved(view))
    }

    /// Takes back the item's open turn, with its entry in `source`, the heap the turn belonged to, when it can't stay
    /// in `target`: its person may not edit items in `target`'s team, or their agent doesn't take work from `target`
    /// (a turn with a live run stays then, and is taken back when the run ends). A turn whose opener can't be traced
    /// goes too.
    async fn take_back_unfit_turn(
        &self,
        txn: &store::DatabaseTransaction,
        source: &Heap,
        target: &Heap,
        principal: Principal,
        item_id: ItemId,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        let Some(turn) = store::turns::find_open_turn_locking(txn, item_id).await? else {
            return Ok(());
        };
        if source.team_id != target.team_id && !self.may_edit_in(txn, &turn, target).await? {
            self.take_back_turn(txn, source, principal, &turn, TakeBackWhy::Moved, now)
                .await?;
            return Ok(());
        }
        if holder_takes_work_from(txn, turn.opened_by, target.id).await? {
            return Ok(());
        }
        if store::runs::list_unended_runs_for_turn_locking(txn, turn.id)
            .await?
            .iter()
            .any(|run| run.is_live(now))
        {
            return Ok(());
        }
        self.take_back_turn(txn, source, principal, &turn, TakeBackWhy::Moved, now)
            .await?;
        Ok(())
    }

    /// After the item's heap changed: takes back the open turns in the heaps made from it, and below them, whose
    /// person's agent no longer takes work from their heap, as taking a heap out of the agent heaps does. A turn with a
    /// live run stays, and is taken back when the run ends ([`Services::release_if_outside_agent_heaps`]); one whose
    /// opener can't be traced is left as it was, since the move changes nothing for it.
    ///
    /// `locked` holds the heaps the move locked. The heaps below are read again under those locks: one made since the
    /// first read is locked here, out of order, which is rare enough that a deadlock aborting one transaction is
    /// accepted.
    async fn take_back_turns_in_made_heaps(
        &self,
        txn: &store::DatabaseTransaction,
        principal: Principal,
        item_id: ItemId,
        locked: &mut HashMap<HeapId, Heap>,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        let below = heaps_below(txn, item_id).await?;
        if below.is_empty() {
            return Ok(());
        }
        for &id in &below {
            if !locked.contains_key(&id)
                && let Some(heap) = store::heaps::lock_heap(txn, id).await?
            {
                locked.insert(id, heap);
            }
        }
        let live: HashSet<TurnId> = store::runs::list_unended_runs_in_heaps(txn, &below, true)
            .await?
            .into_iter()
            .filter(|run| run.is_live(now))
            .map(|run| run.turn_id)
            .collect();
        let mut open = store::turns::list_open_turns_in_heaps(txn, &below, true).await?;
        open.sort_by_key(|(heap_id, turn)| (*heap_id, turn.id));
        for (heap_id, turn) in open {
            if turn.opened_by.is_none() || live.contains(&turn.id) {
                continue;
            }
            if holder_takes_work_from(txn, turn.opened_by, heap_id).await? {
                continue;
            }
            self.take_back_turn(
                txn,
                &locked[&heap_id],
                principal,
                &turn,
                TakeBackWhy::AgentHeapRemoved,
                now,
            )
            .await?;
        }
        Ok(())
    }

    /// Whether the person who opened `turn` may edit items in `target`'s team.
    async fn may_edit_in(
        &self,
        txn: &store::DatabaseTransaction,
        turn: &Turn,
        target: &Heap,
    ) -> Result<bool, ServiceError> {
        let Some(person) = turn.opened_by else {
            return Ok(false);
        };
        let membership = store::teams::find_membership(txn, target.team_id, person).await?;
        Ok(membership.is_some_and(|membership| Permission::EditItems.is_granted_to(membership.role)))
    }
}

/// The heaps made from the item and, down from them, from items in those, archived ones skipped as
/// [`with_made_heaps`] skips them, in heap ID order.
async fn heaps_below(db: &impl store::ConnectionTrait, item_id: ItemId) -> Result<Vec<HeapId>, ServiceError> {
    let made: Vec<Heap> = store::heaps::list_heaps_made_from(db, &[item_id])
        .await?
        .into_iter()
        .filter(|heap| !heap.is_archived())
        .collect();
    if made.is_empty() {
        return Ok(Vec::new());
    }
    let mut below: Vec<HeapId> = with_made_heaps(db, made)
        .await?
        .into_iter()
        .map(|heap| heap.id)
        .collect();
    below.sort();
    Ok(below)
}
