//! Step use cases: adding a step to a task and editing one.
//!
//! A step write never changes the item's version, and an item write never changes a step's, so ticking a step
//! doesn't conflict with someone editing the item (architecture.md, Data model). Both use cases return the whole
//! item, so a client re-renders from one response.

use domain::audit::AuditAction;
use domain::permission::Permission;
use domain::step::{
    NewStep, Step, StepNumber, StepPatch, check_steps_editable, place_step, reorder_steps, step_before,
};
use domain::{ItemId, StepId, Version};
use store::{StoreError, TransactionTrait};

use crate::access::{authorize_heap_write, ensure_not_held, find_item_locking_in};
use crate::audit::{describe_new_step, diff_steps};
use crate::items::{ItemChildren, ItemView, build_item_view, commit_if_in_run, in_run};
use crate::{Principal, ServiceError, Services};

impl Services {
    /// Adds a step to a task, at the end or right after step `fields.after`. The new step is the one with the
    /// highest number in the returned item.
    ///
    /// Fails with [`ItemError::Closed`](domain::item::ItemError::Closed) on a closed item, and with
    /// [`StepError::NeedsTask`](domain::step::StepError::NeedsTask), [`StepError::TooMany`](domain::step::StepError::TooMany)
    /// or [`StepError::AfterNotFound`](domain::step::StepError::AfterNotFound) when the step can't go there.
    pub async fn add_step(
        &self,
        principal: Principal,
        item_id: ItemId,
        fields: NewStep,
    ) -> Result<ItemView, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        // In a run the heap of the run's item and this item's lock in heap ID order, as `claim_run`, `move_item` and
        // `create_item` do: the step may go on an item the run added in another heap.
        let run_heap = match principal.run {
            Some(run_id) => Some(
                self.lock_run_and(&txn, principal, run_id, Some(found.heap_id))
                    .await?
                    .1
                    .id,
            ),
            None => None,
        };
        // Only the run's own heap being archived means the run is over; another archived heap is just archived.
        let access = authorize_heap_write(&txn, principal, found.heap_id, Permission::EditItems)
            .await
            .map_err(|error| {
                if run_heap == Some(found.heap_id) {
                    in_run(principal, error)
                } else {
                    error
                }
            })?;
        // A run may add steps to an item it added, as well as to its own.
        self.check_run_step_add(&txn, principal, &found, self.now()).await?;
        ensure_not_held(&txn, principal, &found).await?;
        // Read again under the heap lock, with locking reads: on MySQL a plain read would see the snapshot fixed by
        // the first read above, not what committed while this waited for the lock.
        let item = find_item_locking_in(&txn, item_id, access.heap.id, found.version).await?;
        check_steps_editable(&item)?;
        let steps = store::steps::list_steps_locking(&txn, item.id).await?;
        let placement = place_step(&item, &steps, fields.after)?;

        let now = self.now();
        // Makes room right after the step it follows. Nothing sits past the end, so appending moves no step.
        if let Some(previous) = placement.position.checked_sub(1) {
            store::steps::shift_positions_after(&txn, item.id, previous).await?;
        }
        let step = Step::new(
            StepId::from_uuid(self.new_id(now)),
            item.id,
            placement,
            fields,
            principal.user_id,
            principal.run,
            now,
        );
        store::steps::insert_step(&txn, &step).await?;
        let entry = self.item_audit_entry(
            &access.heap,
            principal,
            AuditAction::StepAdded,
            &item,
            describe_new_step(&step),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        let children = ItemChildren::read_locking(&txn, item.id).await?;
        let view = build_item_view(&txn, &access.heap, &access.membership, item, children, now).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            heap_id = %access.heap.id,
            item_id = %item_id,
            step = step.number.get(),
            user_id = %principal.user_id,
            "step added"
        );
        Ok(view)
    }

    /// Applies a partial edit to step `number` of an item if the step is still at version `expected`. Fails with
    /// [`ServiceError::NotFound`] when the item has no such step, and with
    /// [`ItemError::Closed`](domain::item::ItemError::Closed) on a closed item.
    ///
    /// A patch with `after` also moves the step in the item's order, and fails with
    /// [`StepError::AfterNotFound`](domain::step::StepError::AfterNotFound) when `after` isn't another step of the
    /// item. Its number never changes.
    ///
    /// A patch that changes nothing, a place that leaves the order as it is included, succeeds and returns the item
    /// unchanged, without an audit entry.
    pub async fn update_step(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: StepNumber,
        patch: StepPatch,
        expected: Version,
    ) -> Result<ItemView, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let access = authorize_heap_write(&txn, principal, found.heap_id, Permission::EditItems)
            .await
            .map_err(|error| in_run(principal, error))?;
        self.check_run_write(&txn, principal, item_id, self.now()).await?;
        ensure_not_held(&txn, principal, &found).await?;
        // Read again under the heap lock, with locking reads: on MySQL a plain read would see the snapshot fixed by
        // the first read above, not what committed while this waited for the lock.
        let item = find_item_locking_in(&txn, item_id, access.heap.id, found.version).await?;
        let steps = store::steps::list_steps_locking(&txn, item.id).await?;
        let current = steps
            .iter()
            .find(|step| step.number == number)
            .ok_or(ServiceError::NotFound)?;
        check_steps_editable(&item)?;
        if current.version != expected {
            return Err(ServiceError::VersionConflict {
                expected,
                current: current.version,
            });
        }

        let now = self.now();
        // The moved step's own position goes through its write below, which bumps its version; the places of the
        // steps it displaced are written without bumping theirs, as `add_step` shifts them.
        let reordered = match patch.after {
            Some(after) => reorder_steps(&steps, number, after)?,
            None => None,
        };
        let mut edited = current.apply_patch(&patch);
        // Changing the words makes the caller their last writer; ticking, dropping or moving a step doesn't.
        if let Some(step) = edited.as_mut()
            && (step.title != current.title || step.context != current.context)
        {
            step.edited_by = Some(principal.user_id);
            step.edited_run_id = principal.run;
        }
        if let Some(moves) = &reordered {
            let moved = edited.get_or_insert_with(|| current.clone());
            if let Some((_, position)) = moves.iter().find(|(id, _)| *id == current.id) {
                moved.position = *position;
            }
        }
        let Some(edited) = edited else {
            let children = ItemChildren {
                steps,
                questions: store::questions::list_questions_locking(&txn, item.id).await?,
                comments: store::comments::list_comments_locking(&txn, item.id).await?,
                runs: store::runs::list_runs_for_item(&txn, item.id, true).await?,
                open_turn: store::turns::find_open_turn_locking(&txn, item.id).await?,
                locking: true,
            };
            let view = build_item_view(&txn, &access.heap, &access.membership, item, children, now).await?;
            // A write in a run that changes nothing still tells the run it was heard.
            commit_if_in_run(txn, principal).await?;
            return Ok(view);
        };
        let saved = store::steps::update_step(&txn, &edited, expected)
            .await?
            .ok_or(ServiceError::VersionConflict {
                expected,
                current: expected.next(),
            })?;
        for (id, position) in reordered.iter().flatten().filter(|(id, _)| *id != current.id) {
            store::steps::set_position(&txn, item.id, *id, *position).await?;
        }
        let places = match patch.after {
            Some(after) if reordered.is_some() => (step_before(&steps, number), after.map_or(0, StepNumber::get)),
            _ => (0, 0),
        };
        let entry = self.item_audit_entry(
            &access.heap,
            principal,
            AuditAction::StepUpdated,
            &item,
            diff_steps(current, &saved, places),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        let children = ItemChildren::read_locking(&txn, item.id).await?;
        let view = build_item_view(&txn, &access.heap, &access.membership, item, children, now).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            heap_id = %access.heap.id,
            item_id = %item_id,
            step = number.get(),
            user_id = %principal.user_id,
            version = saved.version.get(),
            "step updated"
        );
        Ok(view)
    }
}
