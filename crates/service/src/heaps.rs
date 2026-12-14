//! Heap use cases: creating, renaming, moving under another heap, archiving and unarchiving. Heaps are never deleted.
//!
//! Every write locks the heap row, like item and tag writes do, so archiving waits for writes in flight and writes
//! that come after it see the heap archived ([`crate::access::authorize_heap_write`]). A parent change, an archive and
//! an unarchive read the tree they act on, so they lock every heap of the team ([`crate::access::begin_team_write`]).

use domain::audit::{AuditAction, AuditField, EntityType};
use domain::handle::Handle;
use domain::heap::{
    Heap, HeapLink, HeapParentError, HeapPolicy, HeapPolicyPatch, HeapPriority, MAX_TEAM_HEAPS, archived_with,
    check_parent, descendants,
};
use domain::item::{Item, Kind};
use domain::parameter::{ParameterPatch, Weight};
use domain::permission::{Permission, allowed_heap_actions};
use domain::run::{RunError, RunForbidden};
use domain::text::{Context, Name};
use domain::turn::TakeBackWhy;
use domain::validation::Field;
use domain::{HeapId, ItemId, ParameterId, TagId, TeamId, Timestamp, ValidationError, Version};
use serde_json::json;
use std::collections::BTreeSet;
use store::audit::NewAuditEntry;
use store::{StoreError, TransactionTrait};

use crate::access::{
    authorize_heap, authorize_heap_write, authorize_team, begin_team_write, ensure_active, ensure_not_held,
    find_item_locking_in,
};
use crate::agent_heaps::heaps_below;
use crate::audit::{diff_parameters, diff_policies};
use crate::error::handle_taken_on_duplicate;
use crate::handles::{free_heap_slug, retry_derived_slug};
use crate::items::{ensure_tags_in_use, load_heap_tags};
use crate::jira::load_heap_jira_link;
use crate::parameters::{ParameterEntry, list_parameters_in_use, lock_listed};
use crate::teams::{HeapView, count_heap_open_items, load_heap_priority, load_heap_view, to_heap_view, with_origin};
use crate::{Principal, ServiceError, Services};

/// A change to a heap's name, slug, context, links, prepare setting and parent. `None` leaves a field as it is;
/// `Some(None)` clears the context, and `Some` of an empty list clears the links. As a parent it is refused on any heap but the team's root, which has none already.
#[derive(Clone, Debug, Default)]
pub struct HeapPatch {
    pub name: Option<Name>,
    pub slug: Option<Handle>,
    pub context: Option<Option<Context>>,
    /// The heap's whole new list of links, in order.
    pub links: Option<Vec<HeapLink>>,
    /// Whether agents prepare every new item (product.md, Working with agents §4).
    pub agents_prepare: Option<bool>,
    pub parent: Option<Option<HeapId>>,
}

/// New weights for a heap and its parameters, saved together. `None` and unlisted parameters keep their weights.
#[derive(Clone, Debug, Default)]
pub struct WeightsChange {
    pub heap: HeapPolicyPatch,
    /// The heap's whole tag order, the highest first; `None` keeps it, an empty list clears it.
    pub tag_order: Option<Vec<TagId>>,
    pub parameters: Vec<ParameterWeightChange>,
}

/// A new weight for one parameter, if it is still at `version`.
#[derive(Clone, Copy, Debug)]
pub struct ParameterWeightChange {
    pub id: ParameterId,
    pub weight: Weight,
    pub version: Version,
}

/// A heap and its parameters in use, as they are after a weights save.
#[derive(Debug)]
pub struct HeapWeightsView {
    pub heap: HeapView,
    /// By name.
    pub parameters: Vec<ParameterEntry>,
}

impl Services {
    /// Adds an active heap with the default ranking policy to the team, with the `context` when there is one. Without
    /// a `slug`, one is made from the name. Fails with [`ServiceError::HandleTaken`] when another heap of the team
    /// has the slug.
    ///
    /// With an `origin`, the heap is made from that note, which stays as it is: it closes only on `became`. The note
    /// must be an item of a heap of this team ([`ServiceError::NotFound`] otherwise), a note
    /// ([`ServiceError::OriginNotANote`]) and open ([`ServiceError::OriginClosed`]).
    /// Each person's priority for the note's heap is copied to the new heap.
    ///
    /// With a `parent_id`, the heap sits under that heap, which must be an active heap of this team
    /// ([`ServiceError::NotFound`] otherwise, [`HeapParentError::Archived`] if archived). Without one it sits under
    /// the team's root heap, with the same checks. A heap that would sit below [`domain::heap::MAX_TREE_LEVELS`]
    /// fails with [`HeapParentError::TooDeep`], and a team with [`MAX_TEAM_HEAPS`] heaps already, archived ones
    /// counted, with [`ServiceError::TooManyHeaps`].
    ///
    /// In a run the heap must be made from the run's item, with a context, and the run must be live; it goes on
    /// afterwards. Without an origin that is [`RunForbidden::Person`], without a context
    /// [`RunForbidden::AddNeedsContext`], from another item [`RunError::WrongItem`]. A parent other than the heap of
    /// the item is [`RunForbidden::Person`]. The heap a run makes joins the run person's agent heaps, with
    /// `agent_heap_added`.
    #[allow(clippy::too_many_arguments)] // Every one is a field of the new heap.
    pub async fn create_heap(
        &self,
        principal: Principal,
        team_id: TeamId,
        name: Name,
        slug: Option<Handle>,
        context: Option<Context>,
        origin: Option<ItemId>,
        parent_id: Option<HeapId>,
    ) -> Result<HeapView, ServiceError> {
        let derived = slug.is_none();
        retry_derived_slug(derived, || {
            self.try_create_heap(
                principal,
                team_id,
                name.clone(),
                slug.clone(),
                context.clone(),
                origin,
                parent_id,
            )
        })
        .await
    }

    #[allow(clippy::too_many_arguments)] // Every one is a field of the new heap.
    async fn try_create_heap(
        &self,
        principal: Principal,
        team_id: TeamId,
        name: Name,
        slug: Option<Handle>,
        context: Option<Context>,
        origin: Option<ItemId>,
        parent_id: Option<HeapId>,
    ) -> Result<HeapView, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let membership = authorize_team(&txn, principal, team_id, Permission::ManageHeaps).await?;
        let now = self.now();
        self.check_run_make_heap(&txn, principal, origin, context.is_some(), now)
            .await?;
        let origin_item = match origin {
            Some(item_id) => Some(find_note_in_team(&txn, team_id, item_id).await?),
            None => None,
        };
        if principal.run.is_some()
            && let Some(parent_id) = parent_id
            && origin_item.as_ref().map(|note| note.heap_id) != Some(parent_id)
        {
            return Err(RunError::Forbidden(RunForbidden::Person).into());
        }
        let parent_id = match parent_id {
            Some(parent_id) => parent_id,
            None => {
                store::heaps::find_root_heap(&txn, team_id)
                    .await?
                    .ok_or(ServiceError::NotFound)?
                    .id
            }
        };
        // The parent is locked, so an archive of it (which holds every heap of the team) comes before this heap or
        // after it, and in the second case finds the new heap under it. The note's heap is locked too, so the hold
        // check on the note below runs under the heap lock, as in every item write; both are locked in heap ID order,
        // once if they are the same.
        let mut ids: Vec<HeapId> = std::iter::once(parent_id)
            .chain(origin_item.as_ref().map(|note| note.heap_id))
            .collect();
        ids.sort();
        ids.dedup();
        let mut parent = None;
        for heap_id in ids {
            let locked = store::heaps::lock_heap(&txn, heap_id)
                .await?
                .ok_or(ServiceError::NotFound)?;
            if heap_id == parent_id {
                if locked.team_id != team_id {
                    return Err(ServiceError::NotFound);
                }
                parent = Some(locked);
            }
        }
        let parent = parent.ok_or(ServiceError::NotFound)?;
        // Only the parent is locked, not the team, and the team's heaps are read without a lock: two creates at 999
        // heaps can both succeed, and a create racing a parent change of an ancestor can end a level past the cap.
        // The caps bound size, which a few extra heaps don't threaten, so this doesn't lock the team.
        let team_heaps = store::heaps::list_heaps_for_teams(&txn, &[team_id]).await?;
        if team_heaps.len() >= MAX_TEAM_HEAPS {
            return Err(ServiceError::TooManyHeaps);
        }
        check_parent(None, &parent, &team_heaps)?;
        // The note was found before the lock: read it again under it, refused if it moved meanwhile, and check it is
        // still an open note. Making a heap from a note changes what a run's `became` counts, so it is the holder's to
        // do.
        let origin_item = match origin_item {
            Some(found) => {
                let note = find_item_locking_in(&txn, found.id, found.heap_id, found.version).await?;
                check_origin_note(&note)?;
                ensure_not_held(&txn, principal, &note).await?;
                Some(note)
            }
            None => None,
        };
        let slug = match slug {
            Some(slug) => slug,
            None => free_heap_slug(&txn, team_id, &name).await?,
        };
        let heap = Heap {
            id: HeapId::from_uuid(self.new_id(now)),
            team_id,
            slug,
            name,
            policy: HeapPolicy::default(),
            tag_order: Vec::new(),
            context,
            links: Vec::new(),
            agents_prepare: false,
            origin_id: origin_item.as_ref().map(|note| note.id),
            archived_at: None,
            parent_id: Some(parent_id),
            archived_with_id: None,
            version: Version::INITIAL,
        };
        store::heaps::insert_heap(&txn, &heap, now)
            .await
            .map_err(|e| handle_taken_on_duplicate(e, Field::Slug))?;
        let entry = self.heap_audit_entry(
            principal,
            &heap,
            AuditAction::HeapCreated,
            json!({ AuditField::Slug.code(): heap.slug.as_str(), AuditField::Name.code(): heap.name.as_str() }),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        // A heap a run makes from its item joins the working set of the run's agent, so it stays in their agent's reach
        // and shows in their set, whatever happens to the note later. A heap made by hand joins nothing.
        if let Some(run_id) = principal.run {
            let agent_id = store::runs::find_run(&txn, run_id).await?.and_then(|run| run.agent_id);
            self.join_agent_heaps(&txn, principal, heap.id, agent_id, now).await?;
        }
        // A heap made from a note starts with each person's priority for the note's heap. Nobody changed their
        // priority, so nothing is logged in their personal teams.
        let priority = match &origin_item {
            Some(note) => {
                store::heap_priorities::copy_heap_priorities(&txn, note.heap_id, heap.id, now).await?;
                load_heap_priority(&txn, principal.user_id, heap.id).await?
            }
            None => HeapPriority::DEFAULT,
        };
        let view = with_origin(
            &txn,
            HeapView {
                allowed_actions: allowed_heap_actions(&heap, membership.role),
                heap,
                // A new heap has no items.
                open_count: 0,
                priority,
                origin: None,
                jira_link: None,
            },
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            %team_id,
            heap_id = %view.heap.id,
            user_id = %principal.user_id,
            origin = ?view.heap.origin_id,
            in_run = principal.run.is_some(),
            "heap created"
        );
        Ok(view)
    }

    /// The heap with what the caller may do with it. Non-members get [`ServiceError::NotFound`].
    pub async fn load_heap(&self, principal: Principal, heap_id: HeapId) -> Result<HeapView, ServiceError> {
        let access = authorize_heap(&self.db, principal, heap_id, Permission::ViewHeap).await?;
        load_heap_view(
            &self.db,
            self.jira_site(),
            access.heap,
            access.membership.role,
            principal.user_id,
            self.now(),
        )
        .await
    }

    /// Changes the heap's name, slug, context, links, prepare setting or parent if it is still at version `expected`. The
    /// name, slug and parent need [`Permission::ManageHeaps`], the context, the links and the prepare setting
    /// [`Permission::ConfigureHeap`]; a patch that sets a field the caller may not change fails with
    /// [`ServiceError::Forbidden`] and saves nothing. An archived heap is read-only, so
    /// this fails with [`ServiceError::HeapArchived`]. A patch that changes nothing succeeds without an audit entry
    /// or a new version. A save moves the version once; a name, slug or prepare change writes `heap_updated`, a context
    /// or links change `heap_context_updated` (one entry for both) and a parent change `heap_parent_changed`, each when it changes. A slug another
    /// heap of the team has fails with [`ServiceError::HandleTaken`].
    ///
    /// A new parent must be a heap of the same team ([`ServiceError::NotFound`] otherwise), active, and not the heap or
    /// one under it ([`HeapParentError`]). A parent change that takes the heap and what is under it below
    /// [`domain::heap::MAX_TREE_LEVELS`], and deeper than they are now, fails with [`HeapParentError::TooDeep`]. A
    /// parent change reads the whole tree, so it locks every heap of the team.
    /// Only the team's root heap has no parent: clearing another heap's fails with [`HeapParentError::Missing`], and
    /// the root, which has every other heap below it, can't take one. The root follows the team's name and slug, so a
    /// new name or slug on it fails with [`ServiceError::RootHeapFixed`]; its context and prepare setting change as
    /// on any heap. Both checks run before anything is written.
    pub async fn update_heap(
        &self,
        principal: Principal,
        heap_id: HeapId,
        patch: HeapPatch,
        expected: Version,
    ) -> Result<HeapView, ServiceError> {
        let (txn, role, current, team_heaps) = if patch.parent.is_some() {
            let heap = store::heaps::find_heap(&self.db, heap_id)
                .await?
                .ok_or(ServiceError::NotFound)?;
            let (txn, membership, team_heaps) =
                begin_team_write(&self.db, principal, heap.team_id, Permission::ManageHeaps).await?;
            check_patch_roles(membership.role, &patch)?;
            let current = team_heaps
                .iter()
                .find(|heap| heap.id == heap_id)
                .cloned()
                .ok_or(ServiceError::NotFound)?;
            (txn, membership.role, current, team_heaps)
        } else {
            let txn = self.db.begin().await.map_err(StoreError::from)?;
            let access = authorize_heap(&txn, principal, heap_id, Permission::ViewHeap).await?;
            check_patch_roles(access.membership.role, &patch)?;
            let current = lock(&txn, heap_id).await?;
            (txn, access.membership.role, current, Vec::new())
        };
        ensure_active(&current)?;
        if current.version != expected {
            return Err(ServiceError::VersionConflict {
                expected,
                current: current.version,
            });
        }
        let name = patch.name.filter(|name| *name != current.name);
        let slug = patch.slug.filter(|slug| *slug != current.slug);
        let context = patch.context.filter(|context| *context != current.context);
        let links = patch.links.filter(|links| *links != current.links);
        let agents_prepare = patch
            .agents_prepare
            .filter(|prepare| *prepare != current.agents_prepare);
        let parent = patch.parent.filter(|parent| *parent != current.parent_id);
        if name.is_none()
            && slug.is_none()
            && context.is_none()
            && links.is_none()
            && agents_prepare.is_none()
            && parent.is_none()
        {
            return load_heap_view(&txn, self.jira_site(), current, role, principal.user_id, self.now()).await;
        }
        if parent == Some(None) {
            return Err(HeapParentError::Missing.into());
        }
        if current.is_root() && (name.is_some() || slug.is_some()) {
            return Err(ServiceError::RootHeapFixed);
        }

        let heap_named = |id: Option<HeapId>| {
            id.map(|id| {
                team_heaps
                    .iter()
                    .find(|heap| heap.id == id)
                    .ok_or(ServiceError::NotFound)
            })
            .transpose()
        };
        // A parent in another team isn't in the team's heaps, which are locked and read.
        let parent_diff = match parent {
            Some(after) => {
                let after = heap_named(after)?;
                if let Some(after) = after {
                    check_parent(Some(heap_id), after, &team_heaps)?;
                }
                let reference = |heap: Option<&Heap>| {
                    heap.map(|heap| json!({ "id": heap.id.to_string(), "name": heap.name.as_str() }))
                };
                Some(json!({ AuditField::Parent.code(): {
                    "before": reference(heap_named(current.parent_id)?),
                    "after": reference(after),
                } }))
            }
            None => None,
        };

        let mut diff = serde_json::Map::new();
        if let Some(name) = &name {
            diff.insert(
                AuditField::Name.code().into(),
                json!({ "before": current.name.as_str(), "after": name.as_str() }),
            );
        }
        if let Some(slug) = &slug {
            diff.insert(
                AuditField::Slug.code().into(),
                json!({ "before": current.slug.as_str(), "after": slug.as_str() }),
            );
        }
        if let Some(after) = agents_prepare {
            diff.insert(
                AuditField::AgentsPrepare.code().into(),
                json!({ "before": current.agents_prepare, "after": after }),
            );
        }
        let mut context_diff = serde_json::Map::new();
        if let Some(after) = &context {
            context_diff.insert(
                AuditField::Context.code().into(),
                json!({
                    "before": current.context.as_ref().map(Context::as_str),
                    "after": after.as_ref().map(Context::as_str),
                }),
            );
        }
        if let Some(after) = &links {
            context_diff.insert(
                AuditField::Links.code().into(),
                json!({ "before": link_lines(&current.links), "after": link_lines(after) }),
            );
        }
        let edited = Heap {
            name: name.unwrap_or_else(|| current.name.clone()),
            slug: slug.unwrap_or_else(|| current.slug.clone()),
            context: context.unwrap_or_else(|| current.context.clone()),
            links: links.unwrap_or_else(|| current.links.clone()),
            agents_prepare: agents_prepare.unwrap_or(current.agents_prepare),
            parent_id: parent.unwrap_or(current.parent_id),
            ..current.clone()
        };
        // Counted before the commit, so a saved change is never reported as failed. Renaming doesn't change it.
        let open_count = count_heap_open_items(&txn, heap_id, self.now()).await?;
        let now = self.now();
        // The heap's row is written once, with the first entry; the others join it.
        let mut entries = Vec::new();
        if !diff.is_empty() {
            entries.push((AuditAction::HeapUpdated, serde_json::Value::from(diff)));
        }
        if !context_diff.is_empty() {
            entries.push((AuditAction::HeapContextUpdated, serde_json::Value::from(context_diff)));
        }
        entries.extend(parent_diff.map(|diff| (AuditAction::HeapParentChanged, diff)));
        let mut entries = entries.into_iter();
        let Some((action, first)) = entries.next() else {
            return load_heap_view(&txn, self.jira_site(), current, role, principal.user_id, self.now()).await;
        };
        let saved = self
            .write_heap(&txn, principal, &edited, expected, action, first, now)
            .await?;
        for (action, diff) in entries {
            let entry = self.heap_audit_entry(principal, &saved, action, diff, now);
            store::audit::insert_audit_entry(&txn, &entry).await?;
        }
        // The issues of its items link to them by the heap's slug.
        if saved.slug != current.slug {
            store::jira_outbox::mark_heap_items(&txn, &[heap_id], now).await?;
        }
        let priority = load_heap_priority(&txn, principal.user_id, heap_id).await?;
        let jira_link = load_heap_jira_link(&txn, self.jira_site(), heap_id).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(%heap_id, user_id = %principal.user_id, "heap updated");
        with_origin(&self.db, to_heap_view(saved, role, open_count, priority, jira_link)).await
    }

    /// Sets the heap's own weights and its parameters' weights in one transaction, if the heap is still at version
    /// `expected`. The heap's version orders saves through here, even those that change only parameter weights, and
    /// each listed parameter must also be at its given version ([`ServiceError::VersionConflict`]). Edits through
    /// the parameter use cases are guarded by each parameter's version alone. A parameter must be one in use of this heap
    /// ([`domain::parameter::ParameterError::NotInHeap`], [`domain::parameter::ParameterError::Archived`]) and
    /// listed once ([`ValidationError::DuplicateParameter`]). A tag order lists each tag once
    /// ([`ValidationError::DuplicateTag`]) and only tags of this heap ([`ServiceError::TagNotInHeap`]). An archived
    /// heap is read-only ([`ServiceError::HeapArchived`]). Any failure saves nothing.
    ///
    /// Weights equal to the stored ones are skipped. The heap's version moves on whenever any weight changes, with a
    /// `heap_updated` entry only when one of its own weights changes; each parameter whose weight changes gets a
    /// `parameter_updated` entry, and a heap parameter its next version. A team parameter's weight is the heap's, in
    /// its use row, so the team parameter's own version doesn't move. A request that changes nothing succeeds and writes nothing.
    pub async fn update_weights(
        &self,
        principal: Principal,
        heap_id: HeapId,
        change: WeightsChange,
        expected: Version,
    ) -> Result<HeapWeightsView, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let access = authorize_heap_write(&txn, principal, heap_id, Permission::ConfigureHeap).await?;
        let (heap, role) = (access.heap, access.membership.role);
        if heap.version != expected {
            return Err(ServiceError::VersionConflict {
                expected,
                current: heap.version,
            });
        }
        let listed: BTreeSet<ParameterId> = change.parameters.iter().map(|p| p.id).collect();
        if listed.len() != change.parameters.len() {
            return Err(ValidationError::DuplicateParameter.into());
        }

        let tag_order = match &change.tag_order {
            Some(order) => {
                let distinct: BTreeSet<TagId> = order.iter().copied().collect();
                if distinct.len() != order.len() {
                    return Err(ValidationError::DuplicateTag.into());
                }
                load_heap_tags(&txn, heap_id, &distinct).await?;
                ensure_tags_in_use(&txn, &distinct).await?;
                order.clone()
            }
            None => heap.tag_order.clone(),
        };

        let now = self.now();
        let mut parameters_changed = 0_usize;
        for requested in &change.parameters {
            let current = lock_listed(&txn, &heap, requested.id, requested.version).await?;
            let patch = ParameterPatch {
                weight: Some(requested.weight),
                ..ParameterPatch::default()
            };
            let Some(edited) = current.apply_patch(&patch)? else {
                continue;
            };
            if current.is_team_owned() {
                self.write_heap_weight(&txn, &heap, principal, &current, &edited, now)
                    .await?;
            } else {
                let diff = diff_parameters(&current, &edited);
                self.write_parameter(
                    &txn,
                    heap.team_id,
                    Some(heap.id),
                    principal,
                    &edited,
                    AuditAction::ParameterUpdated,
                    diff,
                    now,
                )
                .await?;
            }
            parameters_changed += 1;
        }

        let policy = change.heap.apply(&heap.policy);
        let heap_changed = policy != heap.policy || tag_order != heap.tag_order;
        let heap = if heap_changed {
            let diff = diff_policies(&heap, &policy, &tag_order);
            let edited = Heap {
                policy,
                tag_order,
                ..heap.clone()
            };
            self.write_heap(&txn, principal, &edited, expected, AuditAction::HeapUpdated, diff, now)
                .await?
        } else if parameters_changed > 0 {
            // A save of parameter weights alone moves the heap's version on too, so another weights save made
            // against the policy as it was conflicts. The parameters' own entries record what changed.
            store::heaps::update_heap(&txn, &heap, expected)
                .await?
                .ok_or(ServiceError::VersionConflict {
                    expected,
                    current: expected.next(),
                })?
        } else {
            heap
        };

        let open_count = count_heap_open_items(&txn, heap_id, self.now()).await?;
        let parameters = list_parameters_in_use(&txn, &heap, role).await?;
        let priority = load_heap_priority(&txn, principal.user_id, heap_id).await?;
        let jira_link = load_heap_jira_link(&txn, self.jira_site(), heap_id).await?;
        let heap = with_origin(&txn, to_heap_view(heap, role, open_count, priority, jira_link)).await?;
        if heap_changed || parameters_changed > 0 {
            txn.commit().await.map_err(StoreError::from)?;
            tracing::info!(%heap_id, user_id = %principal.user_id, heap_changed, parameters_changed, "weights updated");
        }
        Ok(HeapWeightsView { heap, parameters })
    }

    /// Sets the caller's own priority for the heap, on an active or an archived heap, whatever their role: it is their
    /// setting, not the heap's data. Non-members get [`ServiceError::NotFound`]. No `If-Match`: the request says what the
    /// priority should end up as, so repeating or racing it is safe, and the last write wins. Setting the stored value
    /// (or the default with no row) succeeds and writes nothing.
    ///
    /// A change is recorded in the caller's personal team and not the heap's, since the value is private and a
    /// team's log would show it to teammates.
    pub async fn set_heap_priority(
        &self,
        principal: Principal,
        heap_id: HeapId,
        priority: HeapPriority,
    ) -> Result<HeapView, ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // The personal team first, as the other writes to it lock it, so they take locks in one order; it also
        // serialises two sets of the same person, so each audit entry's "before" is the value it replaced.
        store::teams::lock_team(&txn, personal_team).await?;
        let access = authorize_heap(&txn, principal, heap_id, Permission::ViewHeap).await?;
        let role = access.membership.role;
        let before = load_heap_priority(&txn, principal.user_id, heap_id).await?;
        if before == priority {
            return load_heap_view(&txn, self.jira_site(), access.heap, role, principal.user_id, self.now()).await;
        }
        let now = self.now();
        store::heap_priorities::upsert_heap_priority(&txn, principal.user_id, heap_id, priority, now).await?;
        let entry = self.team_audit_entry(
            principal,
            personal_team,
            AuditAction::HeapPriorityChanged,
            EntityType::User,
            *principal.user_id.as_uuid(),
            json!({
                AuditField::HeapId.code(): heap_id.to_string(),
                AuditField::Name.code(): access.heap.name.as_str(),
                AuditField::Priority.code(): { "before": before.get(), "after": priority.get() },
            }),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        let view = load_heap_view(&txn, self.jira_site(), access.heap, role, principal.user_id, now).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(%heap_id, user_id = %principal.user_id, priority = priority.get(), "heap priority set");
        Ok(view)
    }

    /// Makes the heap the caller's default heap, replacing any other. Like the priority, it is the caller's own
    /// setting: any role that may view the heap may do it, on an active or an archived heap, and non-members get
    /// [`ServiceError::NotFound`]. Setting the heap that already is the default succeeds and writes nothing.
    pub async fn set_default_heap(&self, principal: Principal, heap_id: HeapId) -> Result<(), ServiceError> {
        self.change_default_heap(principal, heap_id, true).await
    }

    /// Clears the caller's default heap if it is this heap. When their default is another heap, or none, it
    /// succeeds and changes nothing. Access as for [`Services::set_default_heap`].
    pub async fn clear_default_heap(&self, principal: Principal, heap_id: HeapId) -> Result<(), ServiceError> {
        self.change_default_heap(principal, heap_id, false).await
    }

    /// Makes `heap_id` the caller's default heap (`set`), or clears the default if it is `heap_id`. A change is
    /// recorded in the caller's personal team, as for the priority.
    async fn change_default_heap(&self, principal: Principal, heap_id: HeapId, set: bool) -> Result<(), ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // The personal team first, for the lock order and so each entry's "before" is the value it replaced.
        store::teams::lock_team(&txn, personal_team).await?;
        let access = authorize_heap(&txn, principal, heap_id, Permission::ViewHeap).await?;
        let before = store::users::find_default_heap(&txn, principal.user_id).await?;
        let after = if set {
            Some(heap_id)
        } else if before == Some(heap_id) {
            None
        } else {
            return Ok(());
        };
        if before == after {
            return Ok(());
        }
        store::users::set_default_heap(&txn, principal.user_id, after).await?;
        // The names, for account history. The replaced default may be a heap of a team the caller has left: its name
        // now isn't theirs to see, so it is left unnamed.
        let name = access.heap.name.as_str();
        let before_name = match before {
            Some(id) if id == heap_id => Some(name.to_owned()),
            Some(id) => match authorize_heap(&txn, principal, id, Permission::ViewHeap).await {
                Ok(replaced) => Some(replaced.heap.name.as_str().to_owned()),
                Err(ServiceError::NotFound) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        let entry = self.team_audit_entry(
            principal,
            personal_team,
            AuditAction::DefaultHeapChanged,
            EntityType::User,
            *principal.user_id.as_uuid(),
            json!({
                AuditField::HeapId.code(): {
                    "before": before.map(|id| id.to_string()),
                    "after": after.map(|id| id.to_string()),
                },
                AuditField::Name.code(): { "before": before_name, "after": after.map(|_| name) },
            }),
            self.now(),
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(user_id = %principal.user_id, ?after, "default heap changed");
        Ok(())
    }

    /// Makes the heap read-only for everyone. Archiving an archived heap succeeds and changes nothing. The team's
    /// root heap can't be archived: [`ServiceError::RootHeapFixed`].
    ///
    /// A heap with active heaps under it is refused with [`ServiceError::HeapHasDescendants`], which lists them,
    /// unless `with_descendants`: then they are archived with it, each as one that came with this heap.
    pub async fn archive_heap(
        &self,
        principal: Principal,
        heap_id: HeapId,
        with_descendants: bool,
    ) -> Result<HeapView, ServiceError> {
        self.set_archived(principal, heap_id, true, with_descendants).await
    }

    /// Makes an archived heap writable again, with the heaps that were archived with it. Unarchiving an active heap
    /// succeeds and changes nothing. A heap whose parent is archived is refused with
    /// [`ServiceError::HeapParentArchived`].
    pub async fn unarchive_heap(&self, principal: Principal, heap_id: HeapId) -> Result<HeapView, ServiceError> {
        self.set_archived(principal, heap_id, false, false).await
    }

    /// No `If-Match` here: both requests say what the heap should end up as, so repeating or racing them are safe.
    ///
    /// Locks every heap of the team, since the heaps below this one are read and written with it.
    ///
    /// Archiving also takes the heaps made from items in the archived heaps, and below them, out of every agent heaps
    /// they were reached through. Their open turns whose person's agent no longer takes work from them are taken back
    /// ([`Services::take_back_turns_outside_agent_heaps`]), checked after the archive is written so that a turn still
    /// reached by another path stays. Those heaps may be in other teams: they are locked after the team's, out of the
    /// heap ID order a claim takes, which is rare enough that a deadlock aborting one transaction is accepted, as for
    /// a move.
    async fn set_archived(
        &self,
        principal: Principal,
        heap_id: HeapId,
        archived: bool,
        with_descendants: bool,
    ) -> Result<HeapView, ServiceError> {
        let heap = store::heaps::find_heap(&self.db, heap_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let (txn, membership, team_heaps) =
            begin_team_write(&self.db, principal, heap.team_id, Permission::ManageHeaps).await?;
        let role = membership.role;
        let current = team_heaps
            .iter()
            .find(|heap| heap.id == heap_id)
            .cloned()
            .ok_or(ServiceError::NotFound)?;
        if current.is_archived() == archived {
            return load_heap_view(&txn, self.jira_site(), current, role, principal.user_id, self.now()).await;
        }
        if archived && current.is_root() {
            return Err(ServiceError::RootHeapFixed);
        }

        // The heaps that change with this one: the active ones below it to archive, or those that went with it.
        let others: Vec<Heap> = if archived {
            descendants(heap_id, &team_heaps)
                .into_iter()
                .filter(|heap| !heap.is_archived())
                .cloned()
                .collect()
        } else {
            let parent_archived = current
                .parent_id
                .is_some_and(|parent| team_heaps.iter().any(|heap| heap.id == parent && heap.is_archived()));
            if parent_archived {
                return Err(ServiceError::HeapParentArchived);
            }
            archived_with(heap_id, &team_heaps).into_iter().cloned().collect()
        };
        if archived && !others.is_empty() && !with_descendants {
            return Err(ServiceError::HeapHasDescendants { heaps: others });
        }

        // The heaps made from items in those being archived, and below them, read before the archive is written,
        // since the walk skips archived heaps. Those archived here are left out: their turns go with the archive.
        let below: Vec<HeapId> = if archived {
            let archiving: Vec<HeapId> = std::iter::once(heap_id)
                .chain(others.iter().map(|heap| heap.id))
                .collect();
            let made = store::heaps::list_heaps_made_from_items_in(&txn, &archiving).await?;
            heaps_below(&txn, made)
                .await?
                .into_iter()
                .filter(|id| !archiving.contains(id))
                .collect()
        } else {
            Vec::new()
        };

        // Counted before the commit, as in `update_heap`. Archiving doesn't change it.
        let open_count = count_heap_open_items(&txn, heap_id, self.now()).await?;
        let now = self.now();
        let (saved, mut turns_taken_back) = self
            .change_archived(&txn, principal, &current, None, archived, now)
            .await?;
        for heap in &others {
            let (_, taken_back) = self
                .change_archived(&txn, principal, heap, Some(&current), archived, now)
                .await?;
            turns_taken_back += taken_back;
        }
        turns_taken_back += self
            .take_back_turns_outside_agent_heaps(&txn, principal, &below, now)
            .await?;
        let priority = load_heap_priority(&txn, principal.user_id, heap_id).await?;
        let jira_link = load_heap_jira_link(&txn, self.jira_site(), heap_id).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(
            %heap_id,
            user_id = %principal.user_id,
            archived,
            heaps_below = others.len(),
            turns_taken_back,
            "heap archive state changed"
        );
        with_origin(&self.db, to_heap_view(saved, role, open_count, priority, jira_link)).await
    }

    /// Archives or unarchives `heap` and writes its entry, without committing, and returns it with the number of
    /// turns taken back. A heap archived with another (`came_with`) records it, and unarchiving clears it.
    async fn change_archived(
        &self,
        txn: &store::DatabaseTransaction,
        principal: Principal,
        heap: &Heap,
        came_with: Option<&Heap>,
        archived: bool,
        now: Timestamp,
    ) -> Result<(Heap, usize), ServiceError> {
        let changed = Heap {
            archived_at: archived.then_some(now),
            archived_with_id: came_with.filter(|_| archived).map(|with| with.id),
            ..heap.clone()
        };
        // Archiving takes back every open turn of the heap, one entry each: nothing is done in an archived heap, so
        // no agent keeps an item in it. Unarchiving opens nothing.
        let mut turns_taken_back = 0_usize;
        if archived {
            for turn in store::turns::list_open_turns_in_heap_locking(txn, heap.id).await? {
                if self
                    .take_back_turn(txn, heap, principal, &turn, TakeBackWhy::HeapArchived, now)
                    .await?
                {
                    turns_taken_back += 1;
                }
            }
        }
        let action = if archived {
            AuditAction::HeapArchived
        } else {
            AuditAction::HeapUnarchived
        };
        let mut diff = json!({ AuditField::ArchivedAt.code(): {
            "before": heap.archived_at.map(Timestamp::as_millis),
            "after": changed.archived_at.map(Timestamp::as_millis),
        } });
        if let Some(with) = came_with {
            diff[AuditField::ArchivedWith.code()] = json!({ "id": with.id.to_string(), "name": with.name.as_str() });
        }
        let saved = self
            .write_heap(txn, principal, &changed, heap.version, action, diff, now)
            .await?;
        Ok((saved, turns_taken_back))
    }

    /// Writes `heap` and its audit entry, without committing. The caller holds the heap lock.
    #[allow(clippy::too_many_arguments)] // Every one differs between the callers.
    pub(crate) async fn write_heap(
        &self,
        txn: &store::DatabaseTransaction,
        principal: Principal,
        heap: &Heap,
        expected: Version,
        action: AuditAction,
        diff: serde_json::Value,
        now: Timestamp,
    ) -> Result<Heap, ServiceError> {
        let saved = store::heaps::update_heap(txn, heap, expected)
            .await
            .map_err(|e| handle_taken_on_duplicate(e, Field::Slug))?
            .ok_or(ServiceError::VersionConflict {
                expected,
                current: expected.next(),
            })?;
        let entry = self.heap_audit_entry(principal, &saved, action, diff, now);
        store::audit::insert_audit_entry(txn, &entry).await?;
        Ok(saved)
    }

    pub(crate) fn heap_audit_entry(
        &self,
        principal: Principal,
        heap: &Heap,
        action: AuditAction,
        diff: serde_json::Value,
        now: Timestamp,
    ) -> NewAuditEntry {
        NewAuditEntry {
            id: self.new_id(now),
            team_id: heap.team_id,
            heap_id: Some(heap.id),
            actor: principal.user_id,
            action,
            entity_type: EntityType::Heap,
            entity_id: *heap.id.as_uuid(),
            diff,
            run_id: None,
            source: principal.source,
            created_at: now,
        }
    }
}

/// The open note `item_id`, which must be an item of a heap of `team_id`: another team's note is not found.
async fn find_note_in_team(
    txn: &store::DatabaseTransaction,
    team_id: TeamId,
    item_id: ItemId,
) -> Result<Item, ServiceError> {
    let note = store::items::find_item(txn, item_id)
        .await?
        .ok_or(ServiceError::NotFound)?;
    let in_team = store::heaps::find_heap(txn, note.heap_id)
        .await?
        .is_some_and(|heap| heap.team_id == team_id);
    if !in_team {
        return Err(ServiceError::NotFound);
    }
    check_origin_note(&note)?;
    Ok(note)
}

/// Refuses an origin that isn't an open note ([`ServiceError::OriginNotANote`], [`ServiceError::OriginClosed`]).
const fn check_origin_note(note: &Item) -> Result<(), ServiceError> {
    if !matches!(note.kind, Kind::Note) {
        return Err(ServiceError::OriginNotANote { item_id: note.id });
    }
    if note.is_closed() {
        return Err(ServiceError::OriginClosed { item_id: note.id });
    }
    Ok(())
}

/// The heap as read under its row lock.
async fn lock(txn: &store::DatabaseTransaction, heap_id: HeapId) -> Result<Heap, ServiceError> {
    store::heaps::lock_heap(txn, heap_id)
        .await?
        .ok_or(ServiceError::NotFound)
}

/// `Forbidden` unless `role` may change each field `patch` sets. A patch that sets nothing needs the name's permission.
fn check_patch_roles(role: domain::team::Role, patch: &HeapPatch) -> Result<(), ServiceError> {
    let renames = patch.name.is_some() || patch.slug.is_some() || patch.parent.is_some();
    if renames || (patch.context.is_none() && patch.links.is_none() && patch.agents_prepare.is_none()) {
        require(role, Permission::ManageHeaps)?;
    }
    // Every agent run in the heap reads the context as its instructions and gets the links with it, so only an admin
    // writes them.
    if patch.context.is_some() || patch.links.is_some() || patch.agents_prepare.is_some() {
        require(role, Permission::ConfigureHeap)?;
    }
    Ok(())
}

/// The links as the audit diff records them: `"<name> <<url>>"`, in order.
fn link_lines(links: &[HeapLink]) -> Vec<String> {
    links
        .iter()
        .map(|link| format!("{} <{}>", link.name(), link.url()))
        .collect()
}

/// `Forbidden` unless `role` has `permission`.
fn require(role: domain::team::Role, permission: Permission) -> Result<(), ServiceError> {
    if permission.is_granted_to(role) {
        Ok(())
    } else {
        Err(ServiceError::Forbidden(permission))
    }
}
