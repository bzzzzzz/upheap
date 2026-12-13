//! One ranked list across all heaps: the items of every active heap the caller may view, merged into the groups of
//! one list view. The mechanism is in architecture.md, Ranking, Across heaps.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use domain::heap::{Heap, HeapPriority};
use domain::item::StateKind;
use domain::list_view::{Group, ListView};
use domain::team::Role;
use domain::team::Team;
use domain::{HeapId, ParameterId, TeamId, Timestamp};

use crate::items::{ClosedCursor, ItemView, MAX_CLOSED_PAGE, RankedEntry, RankedList, finish_group};
use crate::{Principal, ServiceError, Services};

/// Most rows [`Services::list_ranked_across_heaps`] returns, in all groups together. A person has tens to a few
/// hundred open items across their heaps, so one response holds them all and the list needs no paging; this bounds a
/// pathological one. The count still says how many there are. When the size no longer holds, the list gains a cursor
/// over the merged order.
pub const MAX_ACROSS_HEAPS_ROWS: usize = 500;

/// Most heaps one request ranks: the list across heaps, Waiting for me, and a heap's list with its child heaps. Each
/// heap ranked costs about ten queries, run one after another, so a member of very many heaps, or a heap with very
/// many children, would hold a connection for seconds. Past the cap the heaps with the caller's lowest priority are
/// left out, and the answer says how many.
pub const MAX_HEAPS_PER_REQUEST: usize = 200;

/// Which of `candidates` a request ranks, and how many it leaves out. A candidate is the place of a heap in the
/// store's heap order with the caller's priority for it. Up to `cap` are kept, highest priority first and, among
/// equal priorities, the earlier in heap order.
pub(crate) fn heaps_to_rank(candidates: &[(usize, HeapPriority)], cap: usize) -> (HashSet<usize>, u32) {
    let mut by_priority = candidates.to_vec();
    // The sort is stable, so equal priorities stay in heap order.
    by_priority.sort_by_key(|(_, priority)| std::cmp::Reverse(priority.get()));
    let kept: HashSet<usize> = by_priority.iter().take(cap).map(|(index, _)| *index).collect();
    let left_out = u32::try_from(candidates.len() - kept.len()).unwrap_or(u32::MAX);
    (kept, left_out)
}

/// A row of the merged list: an item as its own heap's list shows it, with the heap and its place in the merge.
#[derive(Debug)]
pub struct AcrossHeapsEntry {
    /// 1-based position within its group across all heaps. `entry.position` stays the position within its heap.
    pub position: u32,
    pub entry: RankedEntry,
    pub heap: Heap,
    pub team: Team,
    /// The caller's priority for the item's heap.
    pub priority: HeapPriority,
}

/// The ranked items of all the caller's heaps, grouped as one [`ListView`] groups them.
#[derive(Debug)]
pub struct AcrossHeapsList {
    /// The time every heap was ranked at. Clients send it back to keep the order stable.
    pub as_of: Timestamp,
    /// How many rows the view lists in all groups, whether or not they all fit under the cap.
    pub count: u32,
    /// Items in pinned states, shown above the rest.
    pub pinned: Vec<AcrossHeapsEntry>,
    /// Items in shown states, including blocked items mixed in.
    pub ranked: Vec<AcrossHeapsEntry>,
    /// Shown blocked items, when they're grouped.
    pub blocked: Vec<AcrossHeapsEntry>,
    /// Items the filters keep but whose state is hidden, summed over heaps.
    pub hidden_count: u32,
    /// Items in progress, summed over the heaps listed, whatever the view and its filters leave out.
    pub in_progress_count: u32,
    /// How many heaps over [`MAX_HEAPS_PER_REQUEST`] were left out, those with the caller's lowest heap priority.
    /// `count`, `hidden_count` and `in_progress_count` don't cover them.
    pub heaps_left_out: u32,
}

/// A closed item of the list across heaps, with the heap it is in.
#[derive(Debug)]
pub struct AcrossHeapsClosedRow {
    pub heap: Heap,
    pub team: Team,
    pub item: ItemView,
}

/// A page of the closed items of all the caller's heaps, most recently closed first.
#[derive(Debug)]
pub struct AcrossHeapsClosedPage {
    pub rows: Vec<AcrossHeapsClosedRow>,
    /// Where the next page starts, or `None` on the last page.
    pub next: Option<ClosedCursor>,
}

/// An entry on its way to the merged list: the place of its heap in the store's heap order, and the heap.
struct Candidate {
    heap_index: usize,
    priority: HeapPriority,
    entry: RankedEntry,
}

impl Candidate {
    /// What the merge orders by: the item's score in its own heap times the caller's priority for that heap.
    fn sort_key(&self) -> f64 {
        self.entry.score * self.priority.as_factor()
    }

    /// The merge order: highest key first, then by heap, then by position in the heap's group. So every heap keeps
    /// its own relative order.
    fn merge_order(&self, other: &Self) -> Ordering {
        other
            .sort_key()
            .total_cmp(&self.sort_key())
            .then_with(|| self.heap_index.cmp(&other.heap_index))
            .then_with(|| self.entry.position.cmp(&other.entry.position))
    }
}

impl Services {
    /// The closed items of the active heaps of the caller's teams where their role may view the heap, most recently
    /// closed first, each as its own heap's Closed list shows it ([`list_closed`](Self::list_closed)). With `team`,
    /// only that team's heaps; the caller must be in it: resolve it with [`resolve_team`](Self::resolve_team) first.
    pub async fn list_closed_across_heaps(
        &self,
        principal: Principal,
        team: Option<TeamId>,
        after: Option<ClosedCursor>,
        limit: u64,
    ) -> Result<AcrossHeapsClosedPage, ServiceError> {
        let mut viewable = self.list_viewable_heaps(principal).await?;
        if let Some(team) = team {
            viewable.retain(|viewable| viewable.team.id == team);
        }
        let heap_ids: Vec<_> = viewable.iter().map(|viewable| viewable.heap.id).collect();
        let limit = limit.clamp(1, MAX_CLOSED_PAGE);
        // One extra row tells whether another page follows.
        let mut items = store::items::list_closed_items_of_heaps(&self.db, &heap_ids, after, limit + 1).await?;
        let has_more = items.len() as u64 > limit;
        items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        let next = items.last().filter(|_| has_more).and_then(|last| {
            last.state
                .closed_at()
                .map(|closed_at| ClosedCursor { closed_at, id: last.id })
        });

        // Each heap builds its own rows, with its tags, parameters and the caller's role there; then the rows go
        // back in the order they were read in.
        let order: Vec<_> = items.iter().map(|item| item.id).collect();
        let mut rows = HashMap::new();
        for viewable in &viewable {
            let (of_heap, rest): (Vec<_>, Vec<_>) =
                items.into_iter().partition(|item| item.heap_id == viewable.heap.id);
            items = rest;
            if of_heap.is_empty() {
                continue;
            }
            for view in self
                .closed_item_views(principal, &viewable.heap, viewable.role, of_heap)
                .await?
            {
                rows.insert(
                    view.item.id,
                    AcrossHeapsClosedRow {
                        heap: viewable.heap.clone(),
                        team: viewable.team.clone(),
                        item: view,
                    },
                );
            }
        }
        Ok(AcrossHeapsClosedPage {
            rows: order.into_iter().filter_map(|id| rows.remove(&id)).collect(),
            next,
        })
    }

    /// The non-closed items of the active heaps of the caller's teams where their role may view the heap, ranked at
    /// one time and shown as `view` says. Each heap is ranked and grouped as its own list does
    /// ([`list_ranked`](Self::list_ranked)); then each group is merged across heaps, ordered by the item's score in
    /// its own heap times the caller's priority for that heap, highest first, then by heap (by name, then ID), then by the
    /// item's position in its heap's group. So every heap's own relative order is kept. At most
    /// [`MAX_ACROSS_HEAPS_ROWS`] rows are returned, taken pinned first, then ranked, then blocked.
    ///
    /// With `team`, only that team's heaps are ranked and merged, and the cap applies to them alone. The caller must
    /// be in the team: resolve it with [`resolve_team`](Self::resolve_team) first.
    ///
    /// At most [`MAX_HEAPS_PER_REQUEST`] heaps are ranked: past that the caller's highest heap priorities are kept,
    /// ties by heap order, and the answer says how many were left out. The counts cover the ranked heaps only.
    ///
    /// `requested_as_of` is honoured as [`list_ranked`](Self::list_ranked) honours it. `view` must sort by priority:
    /// the list across heaps has no heap to resolve a sort by parameter against. It filters by tags and options
    /// only with a `team`, which the caller passes; they must be the team's tags and the options of its parameters
    /// ([`ServiceError::TagNotInTeam`], [`ServiceError::OptionNotInTeam`]). Options of archived team parameters
    /// don't filter. A heap that doesn't use every other parameter the options name is left out unranked, as none of
    /// its items can hold a value for it. Filtering picks rows after each heap is ranked, so the merged order is the
    /// unfiltered one with the other rows taken out. Ranking costs one pass over a heap's non-closed items, so heaps
    /// with none are skipped. Read-only; any member may ask, and nobody sees a heap outside their teams.
    pub async fn list_ranked_across_heaps(
        &self,
        principal: Principal,
        requested_as_of: Option<Timestamp>,
        view: &ListView,
        team: Option<TeamId>,
    ) -> Result<AcrossHeapsList, ServiceError> {
        self.list_ranked_across_heaps_capped(principal, requested_as_of, view, team, MAX_ACROSS_HEAPS_ROWS)
            .await
    }

    /// [`list_ranked_across_heaps`](Self::list_ranked_across_heaps) with at most `max_rows` rows in place of
    /// [`MAX_ACROSS_HEAPS_ROWS`], so the cap can be tested without a row for each of its rows.
    pub async fn list_ranked_across_heaps_capped(
        &self,
        principal: Principal,
        requested_as_of: Option<Timestamp>,
        view: &ListView,
        team: Option<TeamId>,
        max_rows: usize,
    ) -> Result<AcrossHeapsList, ServiceError> {
        let now = self.now();
        let as_of = self.effective_as_of(requested_as_of, now);
        let (view, using) = self.team_filter(team, view).await?;
        let view = &view;
        let mut viewable = self.list_viewable_heaps(principal).await?;
        if let Some(team) = team {
            viewable.retain(|viewable| viewable.team.id == team);
        }
        let heap_ids: Vec<_> = viewable.iter().map(|viewable| viewable.heap.id).collect();
        let with_items = store::items::count_items_by_heap(&self.db, &heap_ids, &StateKind::OPEN, now).await?;

        let priorities = store::heap_priorities::list_heap_priorities(&self.db, principal.user_id, &heap_ids).await?;
        let candidates: Vec<_> = viewable
            .iter()
            .enumerate()
            .filter(|(_, viewable)| {
                with_items.contains_key(&viewable.heap.id)
                    && using.as_ref().is_none_or(|using| using.contains(&viewable.heap.id))
            })
            .map(|(heap_index, viewable)| {
                let priority = priorities
                    .get(&viewable.heap.id)
                    .copied()
                    .unwrap_or(HeapPriority::DEFAULT);
                (heap_index, priority)
            })
            .collect();
        let (kept, heaps_left_out) = heaps_to_rank(&candidates, self.max_heaps_per_request);
        let (mut pinned, mut ranked, mut blocked) = (Vec::new(), Vec::new(), Vec::new());
        let (mut hidden_count, mut in_progress_count) = (0_u32, 0_u32);
        for (heap_index, viewable) in viewable.iter().enumerate() {
            if !kept.contains(&heap_index) {
                continue;
            }
            let RankedList {
                pinned: heap_pinned,
                ranked: heap_ranked,
                blocked: heap_blocked,
                hidden_count: heap_hidden,
                in_progress_count: heap_in_progress,
                ..
            } = self
                .rank_heap_list(
                    viewable.heap.clone(),
                    viewable.role,
                    principal.user_id,
                    as_of,
                    now,
                    view,
                )
                .await?;
            let priority = priorities
                .get(&viewable.heap.id)
                .copied()
                .unwrap_or(HeapPriority::DEFAULT);
            hidden_count = hidden_count.saturating_add(heap_hidden);
            in_progress_count = in_progress_count.saturating_add(heap_in_progress);
            for (group, entries) in [
                (&mut pinned, heap_pinned),
                (&mut ranked, heap_ranked),
                (&mut blocked, heap_blocked),
            ] {
                group.extend(entries.into_iter().map(|entry| Candidate {
                    heap_index,
                    priority,
                    entry,
                }));
            }
        }

        let count = [&pinned, &ranked, &blocked]
            .iter()
            .map(|group| group.len())
            .sum::<usize>();
        let mut room = max_rows;
        let mut merge = |mut group: Vec<Candidate>| {
            group.sort_by(Candidate::merge_order);
            group.truncate(room);
            room -= group.len();
            group
                .into_iter()
                .enumerate()
                .map(|(index, candidate)| {
                    let owner = &viewable[candidate.heap_index];
                    AcrossHeapsEntry {
                        position: u32::try_from(index + 1).unwrap_or(u32::MAX),
                        entry: candidate.entry,
                        heap: owner.heap.clone(),
                        team: owner.team.clone(),
                        priority: candidate.priority,
                    }
                })
                .collect::<Vec<_>>()
        };
        let (pinned, ranked, blocked) = (merge(pinned), merge(ranked), merge(blocked));

        tracing::debug!(
            user_id = %principal.user_id,
            heaps = viewable.len(),
            count,
            as_of = as_of.as_millis(),
            "listed ranked items across heaps"
        );
        Ok(AcrossHeapsList {
            as_of,
            count: u32::try_from(count).unwrap_or(u32::MAX),
            pinned,
            ranked,
            blocked,
            hidden_count,
            in_progress_count,
            heaps_left_out,
        })
    }
}

impl Services {
    /// `view` checked against `team`'s tags and parameters, and trimmed for ranking: the options of archived team
    /// parameters, which don't filter, are dropped. With options of non-archived parameters, also the heaps of the
    /// team that use every one of those parameters now; the others can't hold a value for one, so they have no rows.
    /// Reads nothing for a view without tags and options, or without a team.
    async fn team_filter(
        &self,
        team: Option<TeamId>,
        view: &ListView,
    ) -> Result<(ListView, Option<HashSet<HeapId>>), ServiceError> {
        let Some(team) = team else {
            return Ok((view.clone(), None));
        };
        if !view.filter.tags.is_empty() {
            let team_tags = store::tags::list_team_tags(&self.db, team).await?;
            if let Some(&tag_id) = view
                .filter
                .tags
                .iter()
                .find(|id| !team_tags.iter().any(|tag| tag.id == **id))
            {
                return Err(ServiceError::TagNotInTeam { tag_id });
            }
        }
        if view.filter.options.is_empty() {
            return Ok((view.clone(), None));
        }
        let parameters = store::parameters::list_team_parameters(&self.db, team).await?;
        let mut named: Vec<ParameterId> = Vec::new();
        let mut trimmed = view.clone();
        trimmed.filter.options.clear();
        for &option_id in &view.filter.options {
            let parameter = parameters
                .iter()
                .find(|parameter| parameter.find_option(option_id).is_some())
                .ok_or(ServiceError::OptionNotInTeam { option_id })?;
            if !parameter.is_archived() {
                trimmed.filter.options.insert(option_id);
                if !named.contains(&parameter.id) {
                    named.push(parameter.id);
                }
            }
        }
        if named.is_empty() {
            return Ok((trimmed, None));
        }
        // Each (heap, parameter) pair has one use row, so a heap uses every named parameter when it has that many
        // uses in progress.
        let mut counts: HashMap<HeapId, usize> = HashMap::new();
        for heap_use in store::parameters::list_heap_uses(&self.db, &named).await? {
            if heap_use.stopped_at.is_none() {
                *counts.entry(heap_use.heap_id).or_default() += 1;
            }
        }
        let using = counts
            .into_iter()
            .filter(|(_, count)| *count == named.len())
            .map(|(heap_id, _)| heap_id)
            .collect();
        Ok((trimmed, Some(using)))
    }
}

impl Services {
    /// `heap`'s list, which the caller may view with `role`, together with the items of its active direct child
    /// heaps, merged as [`list_ranked_across_heaps`](Self::list_ranked_across_heaps) merges heaps. The heap is
    /// ranked and checked against `view` as [`list_ranked`](Self::list_ranked) does. Each child is ranked with the
    /// same view, unchecked: a filter on the parent's own tag matches nothing there. A child is left out when the
    /// view filters by an option of a parameter of `heap` that the child doesn't have
    /// ([`ListFilter::can_match_in`](domain::list_view::ListFilter::can_match_in)). Then each merged group is
    /// sorted by the view's sort with `heap`'s parameters. Children share the heap's team, so the caller's role
    /// there is `role`.
    ///
    /// The heap is always ranked. Of the children, at most [`MAX_HEAPS_PER_REQUEST`] less one are kept, highest
    /// priority first, ties by heap order; the others are left out of `child_heaps` and the counts, and
    /// `heaps_left_out` says how many.
    pub(crate) async fn list_ranked_with_children(
        &self,
        principal: Principal,
        heap: Heap,
        role: Role,
        as_of: Timestamp,
        now: Timestamp,
        view: &ListView,
    ) -> Result<RankedList, ServiceError> {
        let parent = self
            .rank_heap_list(heap, role, principal.user_id, as_of, now, view)
            .await?;
        let parent_heap = parent.heap.clone();
        let parent_parameters = store::parameters::list_parameters(&self.db, parent.heap.id).await?;

        let mut heaps: Vec<Heap> = store::heaps::list_heaps_for_teams(&self.db, &[parent.heap.team_id])
            .await?
            .into_iter()
            .filter(|other| {
                other.id == parent.heap.id || (other.parent_id == Some(parent.heap.id) && !other.is_archived())
            })
            .collect();
        if !view.filter.options.is_empty() {
            let child_ids: Vec<_> = heaps
                .iter()
                .filter(|other| other.id != parent.heap.id)
                .map(|other| other.id)
                .collect();
            let child_parameters = store::parameters::list_parameters_of_heaps(&self.db, &child_ids).await?;
            heaps.retain(|other| {
                other.id == parent.heap.id
                    || view.filter.can_match_in(
                        &parent_parameters,
                        child_parameters.get(&other.id).map_or(&[], Vec::as_slice),
                    )
            });
        }
        let heap_ids: Vec<_> = heaps.iter().map(|heap| heap.id).collect();
        let priorities = store::heap_priorities::list_heap_priorities(&self.db, principal.user_id, &heap_ids).await?;
        let children: Vec<_> = heaps
            .iter()
            .enumerate()
            .filter(|(_, child)| child.id != parent_heap.id)
            .map(|(heap_index, child)| {
                (
                    heap_index,
                    priorities.get(&child.id).copied().unwrap_or(HeapPriority::DEFAULT),
                )
            })
            .collect();
        let (kept, heaps_left_out) = heaps_to_rank(&children, self.max_heaps_per_request.saturating_sub(1));
        let heaps: Vec<Heap> = heaps
            .into_iter()
            .enumerate()
            .filter(|(heap_index, heap)| heap.id == parent_heap.id || kept.contains(heap_index))
            .map(|(_, heap)| heap)
            .collect();

        let mut lists = HashMap::from([(parent.heap.id, parent)]);
        for child in heaps.iter().filter(|child| child.id != parent_heap.id) {
            let list = self
                .rank_heap_list_unchecked(child.clone(), role, principal.user_id, as_of, now, view)
                .await?;
            lists.insert(child.id, list);
        }

        let (mut pinned, mut ranked, mut blocked) = (Vec::new(), Vec::new(), Vec::new());
        let mut reminders = Vec::new();
        let (mut hidden_count, mut unfiltered_count, mut in_progress_count) = (0_u32, 0_u32, 0_u32);
        for (heap_index, heap) in heaps.iter().enumerate() {
            let Some(list) = lists.remove(&heap.id) else {
                continue;
            };
            let priority = priorities.get(&heap.id).copied().unwrap_or(HeapPriority::DEFAULT);
            hidden_count = hidden_count.saturating_add(list.hidden_count);
            unfiltered_count = unfiltered_count.saturating_add(list.unfiltered_count);
            in_progress_count = in_progress_count.saturating_add(list.in_progress_count);
            reminders.extend(list.reminders);
            for (group, entries) in [
                (&mut pinned, list.pinned),
                (&mut ranked, list.ranked),
                (&mut blocked, list.blocked),
            ] {
                group.extend(entries.into_iter().map(|entry| Candidate {
                    heap_index,
                    priority,
                    entry,
                }));
            }
        }

        let merged = |group: Group, candidates: Vec<Candidate>| {
            let mut candidates = candidates;
            candidates.sort_by(Candidate::merge_order);
            let mut entries: Vec<RankedEntry> = candidates.into_iter().map(|candidate| candidate.entry).collect();
            finish_group(view, group, &mut entries, &parent_parameters);
            entries
        };
        reminders.sort_by(|a: &ItemView, b: &ItemView| {
            (a.item.arrives_at, a.item.created_at, a.item.key.as_str()).cmp(&(
                b.item.arrives_at,
                b.item.created_at,
                b.item.key.as_str(),
            ))
        });
        let child_heaps = heaps.into_iter().filter(|heap| heap.id != parent_heap.id).collect();
        Ok(RankedList {
            heap: parent_heap,
            role,
            as_of,
            pinned: merged(Group::Pinned, pinned),
            ranked: merged(Group::Ranked, ranked),
            blocked: merged(Group::Blocked, blocked),
            reminders,
            child_heaps,
            hidden_count,
            unfiltered_count,
            in_progress_count,
            heaps_left_out,
        })
    }
}
