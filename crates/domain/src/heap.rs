//! Heaps and their ranking policy.

use crate::handle::Handle;
use crate::parameter::Weight;
use crate::run::RunLink;
use crate::text::{Context, Name, parse_name};
use crate::validation::{Field, ValidationError};
use crate::{HeapId, ItemId, TagId, TeamId, Timestamp, Version};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The heap's ranking weights. Each weight scales one factor's influence relative to the others; `0` turns the
/// factor off. The custom parameters' weights count next to these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapPolicy {
    pub need_weight: Weight,
    pub age_weight: Weight,
    pub deadline_weight: Weight,
    /// Shared by effort and impact, which count together as one value-per-effort factor.
    pub value_weight: Weight,
    /// The weight of the heap's tag order. Off in a new heap: no tag is ranked until an admin orders some.
    pub tags_weight: Weight,
}

impl Default for HeapPolicy {
    fn default() -> Self {
        Self {
            need_weight: Weight::DEFAULT,
            age_weight: Weight::DEFAULT,
            deadline_weight: Weight::DEFAULT,
            value_weight: Weight::DEFAULT,
            tags_weight: Weight::OFF,
        }
    }
}

/// A person's priority for a heap, 1 to 10: where several heaps are ordered together, its items' scores are
/// multiplied by it. Each person has their own for each heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapPriority(u8);

impl HeapPriority {
    pub const MIN: u8 = 1;
    pub const MAX: u8 = 10;
    /// The priority of a heap its person hasn't set one for.
    pub const DEFAULT: Self = Self(Self::MIN);

    /// Takes any integer, so a negative or huge priority from a request is refused as out of range.
    pub fn parse(raw: i64) -> Result<Self, ValidationError> {
        u8::try_from(raw)
            .ok()
            .filter(|p| (Self::MIN..=Self::MAX).contains(p))
            .map(Self)
            .ok_or(ValidationError::PriorityOutOfRange {
                min: Self::MIN,
                max: Self::MAX,
            })
    }

    pub const fn get(self) -> u8 {
        self.0
    }

    /// The multiplier for an item's score.
    pub fn as_factor(self) -> f64 {
        f64::from(self.0)
    }
}

/// A partial edit of the heap's weights. `None` leaves the weight unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapPolicyPatch {
    pub need: Option<Weight>,
    pub age: Option<Weight>,
    pub deadline: Option<Weight>,
    pub value: Option<Weight>,
    pub tags: Option<Weight>,
}

impl HeapPolicyPatch {
    /// `policy` with the weights this patch sets.
    pub fn apply(&self, policy: &HeapPolicy) -> HeapPolicy {
        HeapPolicy {
            need_weight: self.need.unwrap_or(policy.need_weight),
            age_weight: self.age.unwrap_or(policy.age_weight),
            deadline_weight: self.deadline.unwrap_or(policy.deadline_weight),
            value_weight: self.value.unwrap_or(policy.value_weight),
            tags_weight: self.tags.unwrap_or(policy.tags_weight),
        }
    }
}

/// The most levels a team's heap tree may have, counting the root heap as level 1. A size assumption: a team's whole
/// tree is read into memory and walked, and nothing real comes near this. Trees already deeper keep working; only
/// making one deeper is refused.
pub const MAX_TREE_LEVELS: usize = 16;

/// The most heaps a team may have, archived ones and the root counted. A size assumption, like [`MAX_TREE_LEVELS`]:
/// a team's heaps are read together. A team already over it keeps working; only making another heap is refused.
pub const MAX_TEAM_HEAPS: usize = 1_000;

/// Why a heap can't sit under a parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HeapParentError {
    #[error("the parent heap is archived")]
    Archived,
    #[error("a heap can't sit under itself or under a heap below it")]
    Cycle,
    #[error("Every heap sits under the team's root heap")]
    Missing,
    #[error("the heap tree would be deeper than {} levels", MAX_TREE_LEVELS)]
    TooDeep,
}

/// Whether `parent` may be the parent of the heap `heap_id` (`None` for a heap not made yet): not the heap itself or
/// one below it, active, and not taking the heap's subtree below [`MAX_TREE_LEVELS`]. A tree already deeper than that
/// may still be rearranged, as long as the move doesn't put the heap deeper than it is. `team_heaps` are all the
/// heaps of the team.
pub fn check_parent(heap_id: Option<HeapId>, parent: &Heap, team_heaps: &[Heap]) -> Result<(), HeapParentError> {
    let below = heap_id.map(|heap_id| walk(heap_id, team_heaps, &|_| true));
    if let Some(heap_id) = heap_id
        && (parent.id == heap_id || below.iter().flatten().any(|(heap, _)| heap.id == parent.id))
    {
        return Err(HeapParentError::Cycle);
    }
    if parent.is_archived() {
        return Err(HeapParentError::Archived);
    }
    let height = below.iter().flatten().map(|(_, depth)| *depth).max().unwrap_or(0);
    let parent_level = level(parent.id, team_heaps);
    if parent_level + 1 + height > MAX_TREE_LEVELS
        && heap_id.is_none_or(|heap_id| parent_level >= level(heap_id, team_heaps))
    {
        return Err(HeapParentError::TooDeep);
    }
    Ok(())
}

/// The heap's level in its team's tree: 1 for the root, one more for each heap above it. A chain that repeats a heap
/// ends there, and so does one that leaves `team_heaps`.
fn level(heap_id: HeapId, team_heaps: &[Heap]) -> usize {
    let by_id: HashMap<HeapId, &Heap> = team_heaps.iter().map(|heap| (heap.id, heap)).collect();
    let mut seen = HashSet::from([heap_id]);
    let mut level = 1;
    let mut parent = by_id.get(&heap_id).and_then(|heap| heap.parent_id);
    while let Some(id) = parent
        && seen.insert(id)
    {
        level += 1;
        parent = by_id.get(&id).and_then(|heap| heap.parent_id);
    }
    level
}

/// The heaps below `heap_id`, at every depth, depth-first: each heap before its own children, children by name.
pub fn descendants(heap_id: HeapId, team_heaps: &[Heap]) -> Vec<&Heap> {
    walk(heap_id, team_heaps, &|_| true)
        .into_iter()
        .map(|(heap, _)| heap)
        .collect()
}

/// The heaps that went into the archive with `heap_id` and come back with it: those below it, reached through heaps
/// whose `archived_with_id` is `heap_id`. A heap archived on its own earlier is left out, and so is what is under it.
pub fn archived_with(heap_id: HeapId, team_heaps: &[Heap]) -> Vec<&Heap> {
    walk(heap_id, team_heaps, &|heap| heap.archived_with_id == Some(heap_id))
        .into_iter()
        .map(|(heap, _)| heap)
        .collect()
}

/// The children of `start` that `enter` accepts, each followed by its own, with how far below `start` each is (1 for
/// a child). It keeps its own stack, not the call stack, so a tree of any depth is walked; the children are grouped by
/// parent once, so the walk reads each heap once. The rules prevent a cycle in the stored parents; `seen` only keeps
/// the walk from looping forever if one got in anyway.
fn walk<'a>(start: HeapId, team_heaps: &'a [Heap], enter: &impl Fn(&Heap) -> bool) -> Vec<(&'a Heap, usize)> {
    let mut children: HashMap<HeapId, Vec<&Heap>> = HashMap::new();
    for heap in team_heaps.iter().filter(|heap| enter(heap)) {
        if let Some(parent) = heap.parent_id {
            children.entry(parent).or_default().push(heap);
        }
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()).then(a.id.cmp(&b.id)));
    }
    let mut found = Vec::new();
    let mut seen = HashSet::from([start]);
    // Children go on the stack last first, so they come off first to last.
    let mut stack: Vec<(&Heap, usize)> = children
        .get(&start)
        .into_iter()
        .flatten()
        .rev()
        .map(|child| (*child, 1))
        .collect();
    while let Some((heap, depth)) = stack.pop() {
        if seen.insert(heap.id) {
            found.push((heap, depth));
            stack.extend(
                children
                    .get(&heap.id)
                    .into_iter()
                    .flatten()
                    .rev()
                    .map(|child| (*child, depth + 1)),
            );
        }
    }
    found
}

/// For every heap of `team_heaps`, its own count from `own` (0 if missing) plus those of the active heaps below it, at
/// every depth. Each active heap adds its count to every heap above it, so the cost is the heaps times the tree's
/// depth ([`MAX_TREE_LEVELS`]). An archived heap adds nothing: the service keeps an active heap's parent active, so
/// what is below an archived heap is archived too. A chain that repeats a heap ends there, as in `level`.
pub fn open_counts_with_below(team_heaps: &[Heap], own: &HashMap<HeapId, u32>) -> HashMap<HeapId, u32> {
    let count = |id: HeapId| own.get(&id).copied().unwrap_or(0);
    let by_id: HashMap<HeapId, &Heap> = team_heaps.iter().map(|heap| (heap.id, heap)).collect();
    let mut totals: HashMap<HeapId, u32> = team_heaps.iter().map(|heap| (heap.id, count(heap.id))).collect();
    for heap in team_heaps.iter().filter(|heap| !heap.is_archived()) {
        let mut seen = HashSet::from([heap.id]);
        let mut parent = heap.parent_id;
        while let Some(id) = parent
            && seen.insert(id)
            && let Some(total) = totals.get_mut(&id)
        {
            *total += count(heap.id);
            parent = by_id.get(&id).and_then(|above| above.parent_id);
        }
    }
    totals
}

/// A named place that may be useful for the heap's work, such as its repository or a dashboard: a one-line name of 1
/// to 200 characters and an absolute `http` or `https` address, by the same rule as a run's links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeapLink {
    name: String,
    url: String,
}

impl HeapLink {
    pub const NAME_MAX_CHARS: usize = 200;

    pub fn parse(name: &str, url: &str) -> Result<Self, ValidationError> {
        if name.trim().contains(['\n', '\r']) {
            return Err(ValidationError::MultipleLines { field: Field::LinkName });
        }
        let name = parse_name(name, Field::LinkName, Self::NAME_MAX_CHARS)?;
        let url = RunLink::parse_with_userinfo(url, Field::Url)?.as_str().to_owned();
        Ok(Self { name, url })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

/// Checks `raw` (name and address pairs) as a heap's whole list of links, in order. Names are unique, compared
/// exactly after trimming.
pub fn parse_links<N: AsRef<str>, U: AsRef<str>>(raw: &[(N, U)]) -> Result<Vec<HeapLink>, ValidationError> {
    let links = raw
        .iter()
        .map(|(name, url)| HeapLink::parse(name.as_ref(), url.as_ref()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut seen = BTreeSet::new();
    if links.iter().any(|link| !seen.insert(link.name())) {
        return Err(ValidationError::DuplicateLinkName);
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn priority_accepts_1_to_10_only() {
        expect_that!(HeapPriority::parse(1).map(HeapPriority::get), ok(eq(&1)));
        expect_that!(HeapPriority::parse(10).map(HeapPriority::get), ok(eq(&10)));
        for raw in [0, 11, -1, i64::MAX] {
            expect_that!(
                HeapPriority::parse(raw),
                err(eq(&ValidationError::PriorityOutOfRange { min: 1, max: 10 }))
            );
        }
    }

    #[gtest]
    fn link_is_trimmed_and_keeps_its_order() {
        let links = parse_links(&[
            (" Repo ", " https://github.com/x/y "),
            ("Docs", "http://docs.example.com"),
        ]);

        expect_that!(
            links.map(|links| links
                .iter()
                .map(|l| (l.name().to_owned(), l.url().to_owned()))
                .collect::<Vec<_>>()),
            ok(elements_are![
                eq(&("Repo".to_owned(), "https://github.com/x/y".to_owned())),
                eq(&("Docs".to_owned(), "http://docs.example.com".to_owned()))
            ])
        );
    }

    #[gtest]
    fn link_name_is_one_line_of_1_to_200_characters() {
        let url = "https://example.com";
        expect_that!(HeapLink::parse(&"n".repeat(200), url), ok(anything()));
        expect_that!(
            HeapLink::parse("  ", url),
            err(eq(&ValidationError::Empty { field: Field::LinkName }))
        );
        expect_that!(
            HeapLink::parse(&"n".repeat(201), url),
            err(eq(&ValidationError::TooLong {
                field: Field::LinkName,
                max: 200
            }))
        );
        expect_that!(
            HeapLink::parse("a\nb", url),
            err(eq(&ValidationError::MultipleLines { field: Field::LinkName }))
        );
    }

    #[gtest]
    fn link_url_is_a_web_address() {
        for url in ["ftp://x", "javascript:alert(1)", "https://"] {
            expect_that!(
                HeapLink::parse("Repo", url),
                err(eq(&ValidationError::FieldInvalid { field: Field::Url }))
            );
        }
    }

    #[gtest]
    fn link_names_are_unique() {
        expect_that!(
            parse_links(&[("Repo", "https://a.example"), (" Repo", "https://b.example")]),
            err(eq(&ValidationError::DuplicateLinkName))
        );
    }

    fn weight(raw: i64) -> Weight {
        Weight::parse(raw).expect("valid")
    }

    #[gtest]
    fn a_patch_changes_only_the_weights_it_sets() {
        let patch = HeapPolicyPatch {
            need: Some(weight(30)),
            value: Some(weight(0)),
            tags: Some(weight(20)),
            ..HeapPolicyPatch::default()
        };

        let patched = patch.apply(&HeapPolicy::default());

        expect_that!(
            patched,
            eq(HeapPolicy {
                need_weight: weight(30),
                value_weight: weight(0),
                tags_weight: weight(20),
                ..HeapPolicy::default()
            })
        );
        expect_that!(HeapPolicy::default().tags_weight, eq(weight(0)));
        expect_that!(HeapPolicyPatch::default().apply(&patched), eq(patched));
    }

    fn heap(id: u128, name: &str, parent: Option<u128>) -> Heap {
        Heap {
            id: HeapId::from_uuid(uuid::Uuid::from_u128(id)),
            team_id: TeamId::from_uuid(uuid::Uuid::from_u128(1000)),
            slug: Handle::parse(&format!("heap-{id}"), crate::validation::Field::Slug).expect("valid"),
            name: Name::parse(name).expect("valid"),
            policy: HeapPolicy::default(),
            tag_order: Vec::new(),
            context: None,
            links: Vec::new(),
            agents_prepare: false,
            origin_id: None,
            archived_at: None,
            parent_id: parent.map(|id| HeapId::from_uuid(uuid::Uuid::from_u128(id))),
            archived_with_id: None,
            version: Version::INITIAL,
        }
    }

    fn id(raw: u128) -> HeapId {
        HeapId::from_uuid(uuid::Uuid::from_u128(raw))
    }

    fn ids(heaps: &[&Heap]) -> Vec<u128> {
        heaps.iter().map(|heap| heap.id.as_uuid().as_u128()).collect()
    }

    /// 1 > (2 "B", 3 "A" > 4 "C"), and 5 on its own.
    fn tree() -> Vec<Heap> {
        vec![
            heap(1, "Root", None),
            heap(2, "B", Some(1)),
            heap(3, "A", Some(1)),
            heap(4, "C", Some(3)),
            heap(5, "Other", None),
        ]
    }

    #[gtest]
    fn descendants_go_depth_first_with_children_by_name() {
        let heaps = tree();

        expect_that!(ids(&descendants(id(1), &heaps)), elements_are![eq(&3), eq(&4), eq(&2)]);
        expect_that!(ids(&descendants(id(3), &heaps)), elements_are![eq(&4)]);
        expect_that!(descendants(id(5), &heaps), is_empty());
    }

    #[gtest]
    fn descendants_stop_at_a_cycle_in_stored_data() {
        let heaps = vec![heap(1, "A", Some(2)), heap(2, "B", Some(1))];

        expect_that!(ids(&descendants(id(1), &heaps)), elements_are![eq(&2)]);
    }

    #[gtest]
    fn open_counts_with_below_add_the_active_heaps_below() {
        // 1 > 2 > 3 > 4, 5 archived under 2 with 6 archived along with it, 7 on its own with nothing anywhere.
        let mut heaps = vec![
            heap(1, "Root", None),
            heap(2, "A", Some(1)),
            heap(3, "B", Some(2)),
            heap(4, "C", Some(3)),
            heap(5, "Old", Some(2)),
            heap(6, "Under old", Some(5)),
            heap(7, "Empty", None),
        ];
        heaps[4].archived_at = Some(Timestamp::from_millis(1).expect("valid"));
        heaps[5].archived_at = Some(Timestamp::from_millis(1).expect("valid"));
        heaps[5].archived_with_id = Some(id(5));
        let own = HashMap::from([(id(1), 1), (id(2), 2), (id(4), 4), (id(5), 8), (id(6), 16)]);

        let totals = open_counts_with_below(&heaps, &own);

        // Its own and below; none of its own, items two levels down; a leaf; nothing anywhere.
        expect_that!(totals[&id(1)], eq(7));
        expect_that!(totals[&id(2)], eq(6));
        expect_that!(totals[&id(3)], eq(4));
        expect_that!(totals[&id(4)], eq(4));
        expect_that!(totals[&id(7)], eq(0));
        // The archived heaps add nothing above.
        expect_that!(totals[&id(6)], eq(16));
    }

    #[gtest]
    fn a_parent_may_not_be_the_heap_or_below_it() {
        let heaps = tree();

        expect_that!(
            check_parent(Some(id(1)), &heaps[0], &heaps),
            err(eq(HeapParentError::Cycle))
        );
        expect_that!(
            check_parent(Some(id(1)), &heaps[1], &heaps),
            err(eq(HeapParentError::Cycle))
        );
        expect_that!(
            check_parent(Some(id(1)), &heaps[3], &heaps),
            err(eq(HeapParentError::Cycle))
        );
        expect_that!(check_parent(Some(id(4)), &heaps[1], &heaps), ok(eq(())));
        expect_that!(check_parent(Some(id(4)), &heaps[4], &heaps), ok(eq(())));
        expect_that!(check_parent(None, &heaps[3], &heaps), ok(eq(())));
    }

    #[gtest]
    fn a_parent_may_not_be_archived() {
        let mut heaps = tree();
        heaps[4].archived_at = Some(Timestamp::from_millis(1).expect("valid"));

        expect_that!(
            check_parent(None, &heaps[4], &heaps),
            err(eq(HeapParentError::Archived))
        );
        expect_that!(
            check_parent(Some(id(2)), &heaps[4], &heaps),
            err(eq(HeapParentError::Archived))
        );
    }

    #[gtest]
    fn only_a_heap_with_no_parent_is_the_root() {
        expect_that!(heap(1, "A", None).is_root(), eq(true));
        expect_that!(heap(2, "B", Some(1)).is_root(), eq(false));
    }

    #[gtest]
    fn archived_with_follows_only_the_heaps_that_went_with_it() {
        let mut heaps = tree();
        // 3 and 4 went with 1; 2 was archived on its own earlier.
        heaps[2].archived_with_id = Some(id(1));
        heaps[3].archived_with_id = Some(id(1));

        expect_that!(ids(&archived_with(id(1), &heaps)), elements_are![eq(&3), eq(&4)]);
        // Nothing went into the archive with 3 itself.
        expect_that!(archived_with(id(3), &heaps), is_empty());
        // Whatever is under a heap archived on its own stays where it is: 6 went with 1, but is under 2.
        heaps.push(heap(6, "D", Some(2)));
        heaps[5].archived_with_id = Some(id(1));
        expect_that!(ids(&archived_with(id(1), &heaps)), elements_are![eq(&3), eq(&4)]);
    }

    /// A chain of `len` heaps: 1 is the root, and heap n sits under n-1.
    fn chain(len: u128) -> Vec<Heap> {
        (1..=len).map(|n| heap(n, "H", (n > 1).then(|| n - 1))).collect()
    }

    #[gtest]
    fn descendants_of_a_very_deep_chain_do_not_overflow_the_stack() {
        let heaps = chain(100_001);

        expect_that!(descendants(id(1), &heaps).len(), eq(100_000));
    }

    #[gtest]
    fn a_heap_may_not_go_below_the_last_level() {
        let heaps = chain(16);

        expect_that!(
            check_parent(None, &heaps[15], &heaps),
            err(eq(HeapParentError::TooDeep))
        );
        expect_that!(check_parent(None, &heaps[14], &heaps), ok(eq(())));
    }

    #[gtest]
    fn a_tree_past_the_last_level_may_be_rearranged_but_not_deepened() {
        // 1..=20 in a chain, and 21 under 1.
        let mut heaps = chain(20);
        heaps.push(heap(21, "Side", Some(1)));

        // The leaf (level 20) moves up to level 19, still past the cap.
        expect_that!(check_parent(Some(id(20)), &heaps[17], &heaps), ok(eq(())));
        // The side heap moves from level 2 to under the leaf: deeper, and past the cap.
        expect_that!(
            check_parent(Some(id(21)), &heaps[19], &heaps),
            err(eq(HeapParentError::TooDeep))
        );
        // Heap 2 and the 18 levels below it move from level 2 to level 3, under the side heap.
        expect_that!(
            check_parent(Some(id(2)), &heaps[20], &heaps),
            err(eq(HeapParentError::TooDeep))
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heap {
    pub id: HeapId,
    pub team_id: TeamId,
    /// Unique within the team.
    pub slug: Handle,
    pub name: Name,
    pub policy: HeapPolicy,
    /// The heap's tags that take part in ranking, the highest first, each once. Empty when none is ranked.
    pub tag_order: Vec<TagId>,
    /// What the project is and where its work lives, as written; `None` when nobody has written one.
    pub context: Option<Context>,
    /// Named places useful for the heap's work, in the order saved. Empty when there are none.
    pub links: Vec<HeapLink>,
    /// Whether every item added here is sent to an agent to take it one stable state forward (product.md, Working with agents §4).
    pub agents_prepare: bool,
    /// The note this heap was made from, when a note became it. Never changed.
    pub origin_id: Option<ItemId>,
    /// `None` while the heap is active.
    pub archived_at: Option<Timestamp>,
    /// The heap this one sits under, in the same team. An active heap's parent is active. Only the team's root heap
    /// has none.
    pub parent_id: Option<HeapId>,
    /// The heap whose archiving archived this one with it, so unarchiving that heap brings this one back. `None` for
    /// an active heap and for one archived on its own.
    pub archived_with_id: Option<HeapId>,
    pub version: Version,
}

impl Heap {
    /// Whether this is its team's root heap: the only one with no parent.
    pub const fn is_root(&self) -> bool {
        self.parent_id.is_none()
    }

    pub const fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }
}
