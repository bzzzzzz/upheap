//! Ranking: turns a heap's policy and its items into an ordered list with explanations.
//!
//! The formula is versioned. The server uses [`CURRENT_FORMULA`]; tests pin orderings per version, so a formula
//! change is always an explicit test update. Scores are never stored or returned, only positions and
//! contributors.
//!
//! **Need** counts twice: as a factor of its own, for what skipping the item costs, and as the rate at which the
//! item ages. Ideas age slowly, so an old idea doesn't climb past fresh work someone is waiting for; critical items
//! age fast, because every day they wait costs more.
//!
//! **Custom parameters** count like the heap's own factors: each parameter in use adds its weight times where the
//! item's option sits in the parameter's order, from 1 for the first option to 0 for the last. An unset value
//! counts as the last option (product.md, Items §4), and an archived option as the option that replaced it.
//!
//! **Tags** take part through the heap's tag order: an item's highest-ranked tag among those in the order scores
//! from 1 for the first tag down to 0 for the last, times the Tags weight. An item with no ranked tag sits at the
//! middle, 0.5, so tags lift an item above the untagged and a tag low in the order pushes it below. Its other tags
//! never add. With the weight at 0 the component is nothing and the score is the one formula V2 gave.
//!
//! **Held back by** lists the fields the person could change to lift an item: a low need, no due date, unset sizes,
//! a tag low in the order. It follows the formula's weights and its defaults for unset sizes (product.md, Priority §6). A blocker ranked by
//! what it blocks has none, since its own fields don't move it.
//!
//! **Placement** is a multiplier on an item's score, its own or what it inherits, set when a person drops it above or
//! below another item: it is worked out so the item lands halfway between its new neighbours ([`placement_for`]),
//! and kept until the item is placed again or reset. The blocker rule then applies again to the placed scores, with
//! an unplaced item counting by its own score, so a blocker never ranks below what it blocks and follows a placed
//! item both ways: one placed down drops its blocker to just above it, and one placed above its blocker lifts the
//! blocker. A placed blocker stops just above what it blocks. Items with none rank as they did before it existed.
//!
//! **Blockers** take on the priority of the most important item they block, times a small boost, through whole
//! chains. The blocking edges form a forest because cycles are refused on write; the walk still tolerates a cycle
//! in stored data by ignoring the edge that closes it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::due::fuzzy_label;
use crate::heap::HeapPolicy;
use crate::item::{Due, Item, Need, Placement, Size};
use crate::parameter::Parameter;
use crate::tag::Tag;
use crate::{ItemId, OptionId, ParameterId, TagId, Timestamp};

/// A named version of the scoring formula.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaVersion {
    /// V3 plus placement; items with no placement rank as V3 did.
    ///
    /// V3 is V2 plus the Tags factor; with the Tags weight at 0 every score is V2's. V2 is a weighted sum of need, age scaled by need, deadline proximity, value per effort and the custom
    /// parameters. It replaced `V1`, which had no need: items it ranked all count as expected, so they mostly kept
    /// their order, except that a blocker, which takes on 1.1 times the score of what it blocks, could move above
    /// an item it was just below.
    V4,
}

pub const CURRENT_FORMULA: FormulaVersion = FormulaVersion::V4;

/// What a score counts as when it is below this, for a placed item: there is something to scale, and a multiplier
/// stays finite.
const FLOOR: f64 = 1e-6;

/// At most this many contributors are returned per item.
pub const MAX_CONTRIBUTORS: usize = 2;

/// Contributors after the first are shown only from this share of the score up, so noise isn't presented as a
/// reason.
pub const MIN_SECONDARY_SHARE_PERCENT: u8 = 10;

/// The inputs ranking needs from an item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemForRanking<'a> {
    pub id: ItemId,
    /// Shown in the "Blocks …" contributor of the item that blocks this one.
    pub title: &'a str,
    pub waiting_since: Timestamp,
    pub need: Need,
    pub effort: Option<Size>,
    pub impact: Option<Size>,
    pub due: Option<Due>,
    /// The item this one waits for. Ignored when that item isn't among the ranked items.
    pub blocked_by: Option<ItemId>,
    /// The item's option for each custom parameter that is set.
    pub parameters: &'a BTreeMap<ParameterId, OptionId>,
    /// The item's tags; only those in the heap's tag order count.
    pub tags: &'a BTreeSet<TagId>,
    /// The multiplier a person placed the item with.
    pub placement: Option<f64>,
}

impl<'a> From<&'a Item> for ItemForRanking<'a> {
    fn from(item: &'a Item) -> Self {
        Self {
            id: item.id,
            title: item.title.as_str(),
            waiting_since: item.arrives_at.unwrap_or(item.created_at),
            need: item.need,
            effort: item.effort,
            impact: item.impact,
            due: item.due,
            blocked_by: item.blocked_by(),
            parameters: &item.parameters,
            tags: &item.tags,
            placement: item.placement.map(Placement::get),
        }
    }
}

/// Which factor a contributor comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Factor {
    Need,
    Age,
    Deadline,
    Value,
    /// A custom parameter.
    Parameter,
    /// The item's highest-ranked tag in the heap's tag order.
    Tags,
    /// Priority inherited from an item this one blocks.
    Blocks,
    /// The item was placed by hand: "Moved up" or "Moved down".
    Placement,
}

/// One reason for an item's position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contributor {
    pub factor: Factor,
    /// Human-readable explanation, for example "Waiting 3 weeks".
    pub label: String,
    /// This factor's share of the item's score, in whole percent (1 to 100).
    pub share_percent: u8,
}

/// Something that keeps an item from ranking higher, which the person could change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// The need is an idea or nice to have.
    Need,
    /// There is no due date.
    Due,
    /// Effort or impact is unset.
    Size,
    /// The item's best ranked tag is low in the heap's tag order.
    Tags,
}

/// One thing holding an item back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldBack {
    pub gap: Gap,
    /// Human-readable explanation, for example "No due date".
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RankedItem {
    pub item_id: ItemId,
    /// 1-based position, highest priority first.
    pub position: u32,
    /// The score the order is by: the item's own, raised to its blocked items' where it blocks them. Scores of
    /// different heaps compare as numbers, once multiplied by the person's heap priority.
    pub score: f64,
    /// Largest contributors first.
    pub contributors: Vec<Contributor>,
    /// What keeps it from ranking higher, in a fixed order (need, due, sizes, tags); empty for a blocker ranked by what
    /// it blocks.
    pub held_back_by: Vec<HeldBack>,
}

/// Ranks `items` under `policy` and the heap's `parameters` at `as_of`, highest priority first. Archived
/// parameters don't count. `tag_order` is the heap's ranked tags, the highest first.
///
/// An item that blocks others ranks at least as high as each of them. Ties go to the item that blocks the longer
/// chain, then to the older item, then to the lower ID, so the order is fully deterministic.
pub fn rank(
    formula: FormulaVersion,
    policy: &HeapPolicy,
    parameters: &[Parameter],
    tag_order: &[&Tag],
    items: &[ItemForRanking<'_>],
    as_of: Timestamp,
) -> Vec<RankedItem> {
    let parameters: Vec<&Parameter> = parameters.iter().filter(|p| !p.is_archived()).collect();
    let boost = blocker_boost(formula);
    let components: Vec<Vec<Component>> = items
        .iter()
        .map(|item| score_components(formula, policy, &parameters, tag_order, item, as_of))
        .collect();
    let own: Vec<f64> = components.iter().map(|c| c.iter().map(|c| c.value).sum()).collect();
    // Pass 1: the scores the items would have with no placement.
    let unplaced = inherit_from_blocked(items, &own, boost);
    // Pass 2: a placed item's base is its unplaced score times its placement, an unplaced item's is its own score, and
    // the blocker rule applies again, so a blocker follows what it blocks both ways.
    let placed = if items.iter().any(|item| item.placement.is_some()) {
        let bases: Vec<f64> = items
            .iter()
            .zip(&unplaced)
            .zip(&own)
            .map(|((item, unplaced), &own)| {
                item.placement
                    .map_or(own, |placement| unplaced.score.max(FLOOR) * placement)
            })
            .collect();
        let second = inherit_from_blocked(items, &bases, boost);
        Some((bases, second))
    } else {
        None
    };

    /// An item with what its contributors are worked out from.
    type Scored<'a, 'i> = (Inherited, &'a ItemForRanking<'i>, Vec<Component>, Option<Shift>, f64);
    let mut scored: Vec<Scored<'_, '_>> = components
        .into_iter()
        .zip(&unplaced)
        .zip(items)
        .enumerate()
        .map(|(i, ((mut components, first), item))| {
            let (result, base) = match &placed {
                Some((bases, second)) => (
                    Inherited {
                        // A placed item's base came from what it inherited, so its first reason still holds.
                        via: if item.placement.is_some() {
                            second[i].via.or(first.via)
                        } else {
                            second[i].via
                        },
                        ..second[i]
                    },
                    bases[i],
                ),
                None => (*first, own[i]),
            };
            let shift = item.placement.map(|placement| Shift {
                share_percent: percent((result.score - first.score).abs(), result.score.max(first.score)),
                up: placement >= 1.0,
            });
            // The shares are measured against the final score, or for a placed item the unplaced one.
            let share_total = if shift.is_some() {
                first.score.max(FLOOR)
            } else {
                result.score
            };
            let raised = placed.as_ref().and_then(|(_, second)| second[i].via);
            if let Some(via) = result.via {
                // Pass 2's raise is measured from the item's base; otherwise the blocked item's priority from pass 1.
                let value = if raised.is_some() {
                    result.score - base
                } else {
                    first.score - own[i]
                };
                components.push(Component {
                    factor: Factor::Blocks,
                    value,
                    label: format!("Blocks “{}”", items[via].title),
                });
            }
            (result, item, components, shift, share_total)
        })
        .collect();

    scored.sort_by(|(score_a, a, _, _, _), (score_b, b, _, _, _)| {
        score_b
            .score
            .total_cmp(&score_a.score)
            .then_with(|| score_b.height.cmp(&score_a.height))
            .then_with(|| a.waiting_since.cmp(&b.waiting_since))
            .then_with(|| a.id.cmp(&b.id))
    });

    scored
        .into_iter()
        .zip(1u32..)
        .map(
            |((inherited, item, components, shift, share_total), position)| RankedItem {
                item_id: item.id,
                position,
                score: inherited.score,
                contributors: select_contributors(components, share_total, shift),
                held_back_by: if inherited.via.is_some() {
                    Vec::new()
                } else {
                    find_gaps(formula, policy, tag_order, item)
                },
            },
        )
        .collect()
}

/// Which side of the anchor an item is placed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceSide {
    Above,
    Below,
}

/// Why a placement can't be worked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlaceError {
    /// The anchor isn't among the ranked items, or is the item itself.
    #[error("the anchor isn't among the ranked items")]
    AnchorNotRanked,
    /// The item isn't among the ranked items, as a reminder to come isn't.
    #[error("the item isn't among the ranked items")]
    ItemNotRanked,
    /// The multiplier would leave `MIN_PLACEMENT..=MAX_PLACEMENT`.
    #[error("the item can't be placed any further that way; reset the placements around it")]
    OutOfRange,
}

/// The multiplier that puts `item` right above or below `anchor_id` when `items` are ranked at `as_of`.
///
/// `items` are the ranked items of the heap, and `item` must be one of them. The heap is ranked with the item's own
/// placement cleared and every other item's in effect, and the item is left out of the order it is placed in. Its target score is halfway between the anchor's and the neighbour's on that
/// side, a tenth of the anchor's unplaced score past the anchor when there is none, and the next representable score past the anchor when the
/// halfway score isn't strictly past it (equal scores). The multiplier scales the item's unplaced score, the one it
/// has with no placement anywhere, to the target; a second ranking with every placement cleared gives it, since
/// that is the score `rank` multiplies. A multiplier outside `MIN_PLACEMENT..=MAX_PLACEMENT` is refused with
/// [`PlaceError::OutOfRange`].
// The inputs are the ones `rank` takes, plus what is placed where; grouping them would only rename them.
#[allow(clippy::too_many_arguments)]
pub fn placement_for(
    formula: FormulaVersion,
    policy: &HeapPolicy,
    parameters: &[Parameter],
    tag_order: &[&Tag],
    items: &[ItemForRanking<'_>],
    item: &ItemForRanking<'_>,
    anchor_id: ItemId,
    side: PlaceSide,
    as_of: Timestamp,
) -> Result<Placement, PlaceError> {
    let others_placed: Vec<ItemForRanking<'_>> = items
        .iter()
        .map(|other| ItemForRanking {
            placement: if other.id == item.id { None } else { other.placement },
            ..*other
        })
        .collect();
    let ranking = rank(formula, policy, parameters, tag_order, &others_placed, as_of);
    let others: Vec<&RankedItem> = ranking.iter().filter(|ranked| ranked.item_id != item.id).collect();
    let anchor = others
        .iter()
        .position(|ranked| ranked.item_id == anchor_id)
        .ok_or(PlaceError::AnchorNotRanked)?;
    let anchor_score = others[anchor].score;
    // The multiplier scales the score `rank` multiplies, the item's with no placement anywhere.
    let all_cleared: Vec<ItemForRanking<'_>> = items
        .iter()
        .map(|other| ItemForRanking {
            placement: None,
            ..*other
        })
        .collect();
    let unplaced = rank(formula, policy, parameters, tag_order, &all_cleared, as_of);
    let unplaced_score_of = |id: ItemId| {
        unplaced
            .iter()
            .find(|ranked| ranked.item_id == id)
            .map(|ranked| ranked.score.max(FLOOR))
    };
    let neighbour = match side {
        PlaceSide::Above => anchor.checked_sub(1),
        PlaceSide::Below => anchor.checked_add(1),
    }
    .and_then(|index| others.get(index));
    let target = match (neighbour, side) {
        (Some(neighbour), _) => (anchor_score + neighbour.score) / 2.0,
        // Stepping by the anchor's unplaced score, not its placed one, keeps repeated top placements from compounding.
        (None, PlaceSide::Above) => {
            anchor_score + (BEYOND_ANCHOR - 1.0) * unplaced_score_of(anchor_id).unwrap_or(FLOOR)
        }
        (None, PlaceSide::Below) => anchor_score / BEYOND_ANCHOR,
    };
    let beyond_neighbour = |target: f64| {
        neighbour.is_none_or(|neighbour| match side {
            PlaceSide::Above => target < neighbour.score,
            PlaceSide::Below => target > neighbour.score,
        })
    };
    let target = match side {
        PlaceSide::Above if target > anchor_score && beyond_neighbour(target) => target,
        PlaceSide::Above => anchor_score.next_up(),
        PlaceSide::Below if target < anchor_score && beyond_neighbour(target) => target,
        PlaceSide::Below => anchor_score.next_down(),
    };
    let unplaced_score = unplaced_score_of(item.id).ok_or(PlaceError::ItemNotRanked)?;
    let mut multiplier = target.max(FLOOR) / unplaced_score;
    // The division can round back onto the anchor's score; step until the product is strictly past it.
    let is_past_anchor = |multiplier: f64| match side {
        PlaceSide::Above => unplaced_score * multiplier > anchor_score,
        PlaceSide::Below => unplaced_score * multiplier < anchor_score,
    };
    for _ in 0..MAX_TIE_STEPS {
        if is_past_anchor(multiplier) {
            break;
        }
        multiplier = match side {
            PlaceSide::Above => multiplier.next_up(),
            PlaceSide::Below => multiplier.next_down(),
        };
    }
    if !(MIN_PLACEMENT..=MAX_PLACEMENT).contains(&multiplier) {
        return Err(PlaceError::OutOfRange);
    }
    Placement::new(multiplier).ok_or(PlaceError::OutOfRange)
}

/// The smallest and largest multiplier `placement_for` returns.
const MIN_PLACEMENT: f64 = 1e-12;
const MAX_PLACEMENT: f64 = 1e12;

/// How many representable multipliers are tried past the first, when the product lands on the anchor's score.
const MAX_TIE_STEPS: usize = 8;

/// How far past the anchor an item is placed when nothing sits on that side of it: above, by this factor less one of
/// the anchor's unplaced score; below, by dividing its score.
const BEYOND_ANCHOR: f64 = 1.1;

/// What keeps `item` from ranking higher: a low need, no due date and unset sizes and a tag low in the order, each only while its factor
/// counts, since otherwise changing it would move nothing. The need counts through its weight and through the
/// age factor, which it scales. Unset values count as the lowest (product.md, Items §4), and the item answers
/// "why isn't this higher?" with them (Priority §6). Custom parameters are not named.
fn find_gaps(
    formula: FormulaVersion,
    policy: &HeapPolicy,
    tag_order: &[&Tag],
    item: &ItemForRanking<'_>,
) -> Vec<HeldBack> {
    let mut gaps = Vec::new();
    if (policy.need_weight.get() > 0 || policy.age_weight.get() > 0)
        && matches!(item.need, Need::Idea | Need::NiceToHave)
    {
        gaps.push(HeldBack {
            gap: Gap::Need,
            label: format!("Need: {}", item.need.label()),
        });
    }
    if policy.deadline_weight.get() > 0 && item.due.is_none() {
        gaps.push(HeldBack {
            gap: Gap::Due,
            label: "No due date".to_owned(),
        });
    }
    if policy.value_weight.get() > 0 {
        let (unset_effort, unset_impact) = match formula {
            FormulaVersion::V4 => (v4::UNSET_EFFORT, v4::UNSET_IMPACT),
        };
        let label = match (item.effort, item.impact) {
            (None, None) => Some("Effort and impact not set".to_owned()),
            (None, Some(_)) => Some(format!("Effort not set, counts as {}", unset_effort.label())),
            (Some(_), None) => Some(format!("Impact not set, counts as {}", unset_impact.label())),
            (Some(_), Some(_)) => None,
        };
        if let Some(label) = label {
            gaps.push(HeldBack { gap: Gap::Size, label });
        }
    }
    if policy.tags_weight.get() > 0
        && let Some((tag, raw)) = best_tag(tag_order, item)
        && raw < v4::NEUTRAL_TAG
    {
        gaps.push(HeldBack {
            gap: Gap::Tags,
            label: format!("Tagged {}", tag.name.as_str()),
        });
    }
    gaps
}

/// The item's highest-ranked tag among `tag_order`, with its raw score: 1 for the first tag down to 0 for the last,
/// and 1 for a single ranked tag. `None` when the item has none of them.
fn best_tag<'t>(tag_order: &[&'t Tag], item: &ItemForRanking<'_>) -> Option<(&'t Tag, f64)> {
    let last = tag_order.len().saturating_sub(1);
    let (index, tag) = tag_order
        .iter()
        .enumerate()
        .find(|(_, tag)| item.tags.contains(&tag.id))?;
    let raw = if last == 0 {
        1.0
    } else {
        (last - index) as f64 / last as f64
    };
    Some((*tag, raw))
}

/// An item's score after taking on the priority of the items it blocks.
#[derive(Clone, Copy, Debug, Default)]
struct Inherited {
    score: f64,
    /// Index of the directly blocked item the score came from, when it beat the item's own score.
    via: Option<usize>,
    /// Length of the longest chain of items this one blocks, so a blocker wins a tie with what it blocks.
    height: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Visit {
    New,
    Open,
    Done,
}

/// Each item's score as the maximum of its own and `boost` times the inherited score of each item it blocks.
///
/// A memoized depth-first walk, iterative so long chains can't overflow the stack: linear in items and edges.
fn inherit_from_blocked(items: &[ItemForRanking<'_>], own: &[f64], boost: f64) -> Vec<Inherited> {
    let index: HashMap<ItemId, usize> = items.iter().enumerate().map(|(i, item)| (item.id, i)).collect();
    // `blocked[b]` lists the items that wait for item `b`, by ID so the result doesn't depend on input order.
    let mut blocked: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    for (i, item) in items.iter().enumerate() {
        if let Some(&b) = item.blocked_by.and_then(|id| index.get(&id)) {
            blocked[b].push(i);
        }
    }
    for list in &mut blocked {
        list.sort_by_key(|&i| items[i].id);
    }

    let mut result = vec![Inherited::default(); items.len()];
    let mut visit = vec![Visit::New; items.len()];
    for start in 0..items.len() {
        if visit[start] != Visit::New {
            continue;
        }
        visit[start] = Visit::Open;
        let mut stack = vec![(start, 0usize)];
        while let Some((node, next)) = stack.last_mut() {
            let node = *node;
            if let Some(&child) = blocked[node].get(*next) {
                *next += 1;
                // An `Open` child closes a cycle in stored data; its edge is ignored.
                if visit[child] == Visit::New {
                    visit[child] = Visit::Open;
                    stack.push((child, 0));
                }
                continue;
            }
            let mut best = Inherited {
                score: own[node],
                via: None,
                height: 0,
            };
            for &child in blocked[node].iter().filter(|&&c| visit[c] == Visit::Done) {
                let candidate = result[child].score * boost;
                if candidate > best.score {
                    best.score = candidate;
                    best.via = Some(child);
                }
                best.height = best.height.max(result[child].height + 1);
            }
            result[node] = best;
            visit[node] = Visit::Done;
            stack.pop();
        }
    }
    result
}

/// One factor's weighted part of a score, with its explanation.
struct Component {
    factor: Factor,
    value: f64,
    /// Empty when the component counts in the score but isn't offered as a reason.
    label: String,
}

fn score_components(
    formula: FormulaVersion,
    policy: &HeapPolicy,
    parameters: &[&Parameter],
    tag_order: &[&Tag],
    item: &ItemForRanking<'_>,
    as_of: Timestamp,
) -> Vec<Component> {
    match formula {
        FormulaVersion::V4 => v4::components(policy, parameters, tag_order, item, as_of),
    }
}

/// Factor applied to a score a blocker inherits, because finishing both takes more work than finishing one.
const fn blocker_boost(formula: FormulaVersion) -> f64 {
    match formula {
        FormulaVersion::V4 => v4::BLOCKER_BOOST,
    }
}

/// How placing moved an item's score.
#[derive(Clone, Copy)]
struct Shift {
    /// The share of the larger of the placed and the unplaced score that the move is, in whole percent.
    share_percent: u8,
    up: bool,
}

/// The contributors of an item scoring `total`: the placement first when there is one, then the largest components.
fn select_contributors(mut components: Vec<Component>, total: f64, shift: Option<Shift>) -> Vec<Contributor> {
    if total <= 0.0 {
        return Vec::new();
    }
    components.sort_by(|a, b| b.value.total_cmp(&a.value));
    let placed = shift.map(|shift| Contributor {
        factor: Factor::Placement,
        label: if shift.up { "Moved up" } else { "Moved down" }.to_owned(),
        share_percent: shift.share_percent,
    });
    let led = placed.is_some();
    placed
        .into_iter()
        .chain(
            components
                .into_iter()
                .filter(|c| c.value > 0.0 && !c.label.is_empty())
                .map(|c| Contributor {
                    factor: c.factor,
                    label: c.label,
                    share_percent: percent(c.value, total),
                })
                .enumerate()
                .filter(|(index, c)| (*index == 0 && !led) || c.share_percent >= MIN_SECONDARY_SHARE_PERCENT)
                .map(|(_, c)| c),
        )
        .take(MAX_CONTRIBUTORS)
        .collect()
}

/// `part` of `total` in whole percent, 1 to 100.
fn percent(part: f64, total: f64) -> u8 {
    ((part / total) * 100.0).round().clamp(1.0, 100.0) as u8
}

mod v4 {
    //! Each factor yields a value of roughly 0 to 1 for typical items, multiplied by the heap's weight for it.

    use super::{Component, Factor, ItemForRanking, best_tag, fuzzy_label};
    use crate::heap::HeapPolicy;
    use crate::item::{Due, Need, Size};
    use crate::parameter::Parameter;
    use crate::tag::Tag;
    use crate::{Duration, Timestamp};

    /// Age at which the age factor reaches 1. It keeps growing slowly after that.
    const AGE_REFERENCE_DAYS: f64 = 30.0;
    /// Days before an exact deadline at which its pull is half of what it is on the day.
    const DEADLINE_HALF_DAYS: f64 = 3.0;
    /// Past an exact deadline the factor starts at this value and climbs by 1 per week overdue.
    const OVERDUE_BASE: f64 = 2.0;
    /// Past a loose due date the factor climbs by this much per week.
    const LOOSE_PAST_RATE: f64 = 0.1;
    /// A blocker ranks as if it were this much more important than the item it blocks.
    pub(super) const BLOCKER_BOOST: f64 = 1.1;
    /// The raw score of an item with no ranked tag: a tag above it lifts the item, one below it holds the item back.
    pub(super) const NEUTRAL_TAG: f64 = 0.5;
    /// What an unset effort counts as: the largest.
    pub(super) const UNSET_EFFORT: Size = Size::Xl;
    /// What an unset impact counts as: the smallest.
    pub(super) const UNSET_IMPACT: Size = Size::S;

    pub(super) fn components(
        policy: &HeapPolicy,
        parameters: &[&Parameter],
        tag_order: &[&Tag],
        item: &ItemForRanking<'_>,
        as_of: Timestamp,
    ) -> Vec<Component> {
        let mut components = vec![
            tags(policy.tags_weight.get(), tag_order, item),
            age(policy.age_weight.get(), item.need, item.waiting_since, as_of),
            value(policy.value_weight.get(), item),
        ];
        if let Some(due) = item.due {
            components.push(deadline(policy.deadline_weight.get(), due, as_of));
        }
        components.extend(parameters.iter().filter_map(|parameter| custom(parameter, item)));
        // Last, so a tie in the contributors goes to the other factor: most items are expected, which says less.
        components.push(need(policy.need_weight.get(), item.need));
        components
    }

    /// The item's highest-ranked tag in the heap's order. It is a contributor only above neutral, since a neutral
    /// value doesn't separate the item from untagged ones (its label is empty); it still counts in the score.
    fn tags(weight: u16, tag_order: &[&Tag], item: &ItemForRanking<'_>) -> Component {
        let best = best_tag(tag_order, item);
        let raw = best.map_or(NEUTRAL_TAG, |(_, raw)| raw);
        let label = match best {
            Some((tag, raw)) if raw > NEUTRAL_TAG => format!("Tagged {}", tag.name.as_str()),
            _ => String::new(),
        };
        Component {
            factor: Factor::Tags,
            value: f64::from(weight) * raw,
            label,
        }
    }

    /// Where the item's option sits in the parameter's order: 1 for the first, 0 for the last. Unset values add
    /// nothing, the same as the last option; so a parameter with a single option adds nothing either.
    fn custom(parameter: &Parameter, item: &ItemForRanking<'_>) -> Option<Component> {
        let value = item
            .parameters
            .get(&parameter.id)
            .and_then(|option| parameter.resolve(*option))?;
        let last = parameter.options.len().saturating_sub(1);
        let raw = if last == 0 {
            0.0
        } else {
            (last - value.rank) as f64 / last as f64
        };
        Some(Component {
            factor: Factor::Parameter,
            value: f64::from(parameter.weight.get()) * raw,
            label: format!("{}: {}", parameter.name.as_str(), value.option.label.as_str()),
        })
    }

    /// What skipping the item costs. The steps are set against the deadline factor, so they read in its terms: a
    /// nice-to-have pulls like a deadline nine days off, an expected item like one three days off, and a critical
    /// item like an exact deadline that has just passed. An idea adds nothing.
    ///
    /// Expected, the step most items have, is worth half of the best value per effort and of a month of waiting,
    /// so it doesn't crowd them out of the contributors.
    const fn need_points(need: Need) -> f64 {
        match need {
            Need::Idea => 0.0,
            Need::NiceToHave => 0.25,
            Need::Expected => 0.5,
            Need::Critical => 2.0,
        }
    }

    /// How fast an item ages, against an expected item. An idea takes four months to age as much as an expected
    /// item does in one; a critical item ages half again as fast.
    const fn aging_rate(need: Need) -> f64 {
        match need {
            Need::Idea => 0.25,
            Need::NiceToHave => 0.5,
            Need::Expected => 1.0,
            Need::Critical => 1.5,
        }
    }

    fn need(weight: u16, need: Need) -> Component {
        Component {
            factor: Factor::Need,
            value: f64::from(weight) * need_points(need),
            label: format!("Need: {}", need.label()),
        }
    }

    /// Age scaled by need. When the rate isn't an expected item's, the label says so, since an idea's need adds
    /// nothing and has no contributor of its own to explain why it sits low.
    fn age(weight: u16, need: Need, created_at: Timestamp, as_of: Timestamp) -> Component {
        let days = as_of.since(created_at).as_days_f64().max(0.0);
        let raw = aging_rate(need) * (1.0 + days).ln() / (1.0 + AGE_REFERENCE_DAYS).ln();
        Component {
            factor: Factor::Age,
            value: f64::from(weight) * raw,
            label: describe_wait(as_of.since(created_at), need),
        }
    }

    fn describe_wait(waited: Duration, need: Need) -> String {
        let days = waited.as_days_f64().floor() as i64;
        let wait = match days {
            ..1 => return "Added today".to_owned(),
            1 => "Waiting 1 day".to_owned(),
            2..14 => format!("Waiting {days} days"),
            14..61 => format!("Waiting {} weeks", days / 7),
            _ => format!("Waiting {} months", days / 30),
        };
        match need {
            Need::Expected => wait,
            Need::Idea | Need::NiceToHave => format!("{wait} ({}, ages slowly)", need.label().to_lowercase()),
            Need::Critical => format!("{wait} (critical, ages fast)"),
        }
    }

    fn deadline(weight: u16, due: Due, as_of: Timestamp) -> Component {
        let days_left = due.at.since(as_of).as_days_f64();
        let raw = match (due.firm, days_left >= 0.0) {
            (_, true) => 1.0 / (1.0 + days_left / DEADLINE_HALF_DAYS),
            (true, false) => OVERDUE_BASE + (-days_left) / 7.0,
            (false, false) => 1.0 + LOOSE_PAST_RATE * (-days_left) / 7.0,
        };
        let label = match (due.firm, days_left >= 0.0) {
            (false, _) => format!("Due {}", fuzzy_label(due.at, as_of)),
            (true, true) => describe_days_left(days_left.floor() as i64),
            (true, false) => describe_overdue((-days_left).ceil() as i64),
        };
        Component {
            factor: Factor::Deadline,
            value: f64::from(weight) * raw,
            label,
        }
    }

    fn describe_days_left(days: i64) -> String {
        match days {
            0 => "Due within a day".to_owned(),
            1 => "Due in 1 day".to_owned(),
            _ => format!("Due in {days} days"),
        }
    }

    fn describe_overdue(days: i64) -> String {
        match days {
            ..=1 => "Overdue by 1 day".to_owned(),
            _ => format!("Overdue by {days} days"),
        }
    }

    /// Value per effort. Unset impact counts as the smallest, unset effort as the largest.
    fn value(weight: u16, item: &ItemForRanking<'_>) -> Component {
        let impact = item.impact.unwrap_or(UNSET_IMPACT);
        let effort = item.effort.unwrap_or(UNSET_EFFORT);
        let ratio = points(impact) / points(effort);
        // log2 of the ratio runs from -3 to 3; map that onto 0 to 1.
        let raw = (ratio.log2() + 3.0) / 6.0;
        let label = format!(
            "{} impact, {} effort",
            describe_size(item.impact),
            describe_size(item.effort)
        );
        Component {
            factor: Factor::Value,
            value: f64::from(weight) * raw,
            label,
        }
    }

    const fn points(size: Size) -> f64 {
        match size {
            Size::S => 1.0,
            Size::M => 2.0,
            Size::L => 4.0,
            Size::Xl => 8.0,
        }
    }

    const fn describe_size(size: Option<Size>) -> &'static str {
        match size {
            None => "unset",
            Some(size) => size.label(),
        }
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;
    use proptest::prelude::*;
    use uuid::Uuid;

    use super::*;
    use crate::Duration;
    use crate::parameter::Weight;

    fn day(n: i64) -> Timestamp {
        Timestamp::from_millis(1_798_804_800_000 + Duration::from_days(n).as_millis()).expect("in range")
    }

    fn id(n: u128) -> ItemId {
        ItemId::from_uuid(Uuid::from_u128(n))
    }

    static NO_VALUES: BTreeMap<ParameterId, OptionId> = BTreeMap::new();
    static NO_TAGS: BTreeSet<TagId> = BTreeSet::new();

    fn item(n: u128, created_day: i64) -> ItemForRanking<'static> {
        ItemForRanking {
            id: id(n),
            title: "Item",
            waiting_since: day(created_day),
            need: Need::Expected,
            effort: None,
            impact: None,
            due: None,
            blocked_by: None,
            parameters: &NO_VALUES,
            tags: &NO_TAGS,
            placement: None,
        }
    }

    /// Every heap weight at 0.
    fn all_off() -> HeapPolicy {
        let off = Weight::parse(0).expect("valid");
        HeapPolicy {
            need_weight: off,
            age_weight: off,
            deadline_weight: off,
            value_weight: off,
            tags_weight: off,
        }
    }

    fn position_of(ranked: &[RankedItem], item: ItemId) -> usize {
        ranked.iter().position(|r| r.item_id == item).expect("ranked")
    }

    fn order(ranked: &[RankedItem]) -> Vec<ItemId> {
        ranked.iter().map(|r| r.item_id).collect()
    }

    /// Five items that rank by age alone, oldest first: 1, 2, 3, 4, 5.
    fn aged() -> Vec<ItemForRanking<'static>> {
        (1..=5).map(|n| item(n, -10 * (6 - n as i64))).collect()
    }

    /// `items` ranked at day 0 after `moved` is placed on `side` of `anchor`, with the placement it got.
    fn ranked_after_placing(
        items: &[ItemForRanking<'static>],
        moved: ItemId,
        anchor: ItemId,
        side: PlaceSide,
    ) -> (Vec<ItemId>, Vec<RankedItem>) {
        let policy = HeapPolicy::default();
        let item = *items.iter().find(|i| i.id == moved).expect("in items");
        let placement =
            placement_for(CURRENT_FORMULA, &policy, &[], &[], items, &item, anchor, side, day(0)).expect("placeable");
        let placed: Vec<_> = items
            .iter()
            .map(|i| ItemForRanking {
                placement: (i.id == moved).then_some(placement.get()),
                ..*i
            })
            .collect();
        let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &placed, day(0));
        (order(&ranked), ranked)
    }

    #[gtest]
    fn placing_an_item_above_another_puts_it_right_above() {
        let items = aged();

        let (placed, _) = ranked_after_placing(&items, id(5), id(3), PlaceSide::Above);

        expect_that!(
            placed,
            elements_are![eq(&id(1)), eq(&id(2)), eq(&id(5)), eq(&id(3)), eq(&id(4))]
        );
    }

    #[gtest]
    fn placing_an_item_below_another_puts_it_right_below() {
        let items = aged();

        let (placed, _) = ranked_after_placing(&items, id(1), id(3), PlaceSide::Below);

        expect_that!(
            placed,
            elements_are![eq(&id(2)), eq(&id(3)), eq(&id(1)), eq(&id(4)), eq(&id(5))]
        );
    }

    #[gtest]
    fn placing_an_item_above_the_top_or_below_the_bottom_puts_it_there() {
        let items = aged();

        let (top, _) = ranked_after_placing(&items, id(5), id(1), PlaceSide::Above);
        let (bottom, _) = ranked_after_placing(&items, id(1), id(5), PlaceSide::Below);

        expect_that!(
            top,
            elements_are![eq(&id(5)), eq(&id(1)), eq(&id(2)), eq(&id(3)), eq(&id(4))]
        );
        expect_that!(
            bottom,
            elements_are![eq(&id(2)), eq(&id(3)), eq(&id(4)), eq(&id(5)), eq(&id(1))]
        );
    }

    #[gtest]
    fn placing_an_already_placed_item_again_lands_where_asked() {
        let items = aged();
        let (_, first) = ranked_after_placing(&items, id(5), id(1), PlaceSide::Above);
        let policy = HeapPolicy::default();
        let before = placement_for(
            CURRENT_FORMULA,
            &policy,
            &[],
            &[],
            &items,
            &items[4],
            id(1),
            PlaceSide::Above,
            day(0),
        )
        .expect("placeable");
        let items_placed: Vec<_> = items
            .iter()
            .map(|i| ItemForRanking {
                placement: (i.id == id(5)).then_some(before.get()),
                ..*i
            })
            .collect();

        let again = placement_for(
            CURRENT_FORMULA,
            &policy,
            &[],
            &[],
            &items_placed,
            &items_placed[4],
            id(2),
            PlaceSide::Below,
            day(0),
        )
        .expect("placeable");
        let items_again: Vec<_> = items
            .iter()
            .map(|i| ItemForRanking {
                placement: (i.id == id(5)).then_some(again.get()),
                ..*i
            })
            .collect();
        let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &items_again, day(0));

        expect_that!(order(&first)[0], eq(id(5)));
        expect_that!(
            order(&ranked),
            elements_are![eq(&id(1)), eq(&id(2)), eq(&id(5)), eq(&id(3)), eq(&id(4))]
        );
    }

    #[gtest]
    fn a_placed_items_first_contributor_says_which_way() {
        let items = aged();

        let (_, up) = ranked_after_placing(&items, id(5), id(1), PlaceSide::Above);
        let (_, down) = ranked_after_placing(&items, id(1), id(5), PlaceSide::Below);

        expect_that!(up[0].contributors[0].factor, eq(Factor::Placement));
        expect_that!(up[0].contributors[0].label, eq("Moved up"));
        let moved_down = down.iter().find(|r| r.item_id == id(1)).expect("ranked");
        expect_that!(moved_down.contributors[0].factor, eq(Factor::Placement));
        expect_that!(moved_down.contributors[0].label, eq("Moved down"));
        expect_that!(moved_down.contributors.len(), le(MAX_CONTRIBUTORS));
    }

    #[gtest]
    fn a_blocker_placed_below_what_it_blocks_still_ranks_above_it() {
        let mut items = aged();
        // Item 1, the oldest, blocks item 5, the newest.
        items[4].blocked_by = Some(id(1));

        let (placed, _) = ranked_after_placing(&items, id(1), id(5), PlaceSide::Below);

        expect_that!(position_in(&placed, id(1)), lt(position_in(&placed, id(5))));
    }

    #[gtest]
    fn an_item_placed_above_its_blocker_lifts_the_blocker() {
        let mut items = aged();
        // Item 4 waits for item 1, the oldest and so the first.
        items[3].blocked_by = Some(id(1));
        // The blocked item is placed above everything.
        let (placed, _) = ranked_after_placing(&items, id(4), id(1), PlaceSide::Above);

        expect_that!(position_in(&placed, id(1)), lt(position_in(&placed, id(4))));
        expect_that!(position_in(&placed, id(4)), lt(position_in(&placed, id(2))));
    }

    #[gtest]
    fn a_blocker_placed_down_stays_marked_down_and_just_above_what_it_blocks() {
        let mut items = aged();
        // Item 5, the newest, blocks item 1, the oldest, so the order is 5, 1, 2, 3, 4.
        items[0].blocked_by = Some(id(5));
        let policy = HeapPolicy::default();
        let placement = placement_for(
            CURRENT_FORMULA,
            &policy,
            &[],
            &[],
            &items,
            &items[4],
            id(1),
            PlaceSide::Below,
            day(0),
        )
        .expect("placeable");
        let placed: Vec<_> = items
            .iter()
            .map(|i| ItemForRanking {
                placement: (i.id == id(5)).then_some(placement.get()),
                ..*i
            })
            .collect();

        let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &placed, day(0));
        let blocker = ranked.iter().find(|r| r.item_id == id(5)).expect("ranked");

        expect_that!(placement.direction(), eq(crate::item::PlacementDirection::Down));
        expect_that!(
            order(&ranked),
            elements_are![eq(&id(5)), eq(&id(1)), eq(&id(2)), eq(&id(3)), eq(&id(4))]
        );
        expect_that!(blocker.contributors[0].label, eq("Moved down"));

        // With the blocked item gone nothing lifts the placed one, so it ranks lower than it would unplaced.
        let without_blocked: Vec<_> = placed.iter().filter(|i| i.id != id(1)).copied().collect();
        let unplaced: Vec<_> = without_blocked
            .iter()
            .map(|i| ItemForRanking { placement: None, ..*i })
            .collect();
        let after = rank(CURRENT_FORMULA, &policy, &[], &[], &without_blocked, day(0));
        let before = rank(CURRENT_FORMULA, &policy, &[], &[], &unplaced, day(0));
        let score = |ranked: &[RankedItem]| ranked.iter().find(|r| r.item_id == id(5)).expect("ranked").score;
        expect_that!(score(&after), lt(score(&before)));
    }

    #[gtest]
    fn placing_between_equal_scores_still_moves_the_item() {
        for age in [0, 1, 3, 7, 10, 13, 29, 30, 100, 365] {
            let items: Vec<_> = (1..=3).map(|n| item(n, -age)).collect();

            let (above, _) = ranked_after_placing(&items, id(3), id(2), PlaceSide::Above);
            let (below, _) = ranked_after_placing(&items, id(2), id(3), PlaceSide::Below);

            expect_that!(
                position_in(&above, id(3)),
                lt(position_in(&above, id(2))),
                "above, age {age}"
            );
            expect_that!(
                position_in(&below, id(2)),
                gt(position_in(&below, id(3))),
                "below, age {age}"
            );
        }
    }

    /// `items` with `moved` placed on `side` of `anchor`, the other placements kept.
    fn placed_on(
        items: &[ItemForRanking<'static>],
        moved: ItemId,
        anchor: ItemId,
        side: PlaceSide,
    ) -> Vec<ItemForRanking<'static>> {
        let item = *items.iter().find(|i| i.id == moved).expect("in items");
        let placement = placement_for(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            items,
            &item,
            anchor,
            side,
            day(0),
        )
        .expect("placeable");
        items
            .iter()
            .map(|i| ItemForRanking {
                placement: if i.id == moved {
                    Some(placement.get())
                } else {
                    i.placement
                },
                ..*i
            })
            .collect()
    }

    #[gtest]
    fn placing_a_blocker_of_a_placed_item_lands_where_asked() {
        let mut items: Vec<_> = (1..=10).map(|n| item(n, -10 * (11 - n as i64))).collect();
        // Item 10 blocks item 9.
        items[8].blocked_by = Some(id(10));
        // Placing 9 above 8 lifts 10 with it.
        let items = placed_on(&items, id(9), id(8), PlaceSide::Above);

        let items = placed_on(&items, id(10), id(5), PlaceSide::Above);

        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0));
        let order = order(&ranked);
        expect_that!(position_in(&order, id(10)) + 1, eq(position_in(&order, id(5))));
    }

    #[gtest]
    fn a_blocker_follows_what_it_blocks_when_that_is_placed_down() {
        let mut items = aged();
        // Item 5, the newest, blocks item 1, the oldest, so the order is 5, 1, 2, 3, 4.
        items[0].blocked_by = Some(id(5));

        let (placed, ranked) = ranked_after_placing(&items, id(1), id(4), PlaceSide::Below);

        // The blocker takes 1.1 times the score of what it blocks, which is placed a tenth below the last item, so
        // it ends level with that item, ahead of it by the longer chain it blocks.
        expect_that!(
            placed,
            elements_are![eq(&id(2)), eq(&id(3)), eq(&id(5)), eq(&id(4)), eq(&id(1))]
        );
        let blocker = ranked.iter().find(|r| r.item_id == id(5)).expect("ranked");
        // It is ranked by what it blocks, so nothing of its own is held back.
        expect_that!(blocker.held_back_by, is_empty());
    }

    #[gtest]
    fn a_placed_down_items_shares_are_not_above_its_unplaced_ones() {
        let items = aged();
        let policy = HeapPolicy::default();
        let before = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));
        let unplaced = &before.iter().find(|r| r.item_id == id(1)).expect("ranked").contributors;

        let (_, ranked) = ranked_after_placing(&items, id(1), id(5), PlaceSide::Below);
        let placed = &ranked.iter().find(|r| r.item_id == id(1)).expect("ranked").contributors;

        expect_that!(placed[0].label, eq("Moved down"));
        for contributor in &placed[1..] {
            let was = unplaced
                .iter()
                .find(|c| c.label == contributor.label)
                .expect("was there");
            expect_that!(
                contributor.share_percent,
                le(was.share_percent),
                "{}",
                contributor.label
            );
        }
    }

    #[gtest]
    fn repeated_placements_above_the_top_stay_in_range() {
        let mut items = vec![item(1, -10), item(2, -5)];
        let policy = HeapPolicy::default();

        for round in 0..10_000 {
            let (moved, anchor) = if round % 2 == 0 { (1, 2) } else { (2, 1) };
            let moved_item = *items.iter().find(|i| i.id == id(moved)).expect("in items");
            let placement = placement_for(
                CURRENT_FORMULA,
                &policy,
                &[],
                &[],
                &items,
                &moved_item,
                id(anchor),
                PlaceSide::Above,
                day(0),
            );
            expect_that!(placement, ok(anything()), "round {round}");
            let Ok(placement) = placement else { return };
            items
                .iter_mut()
                .find(|i| i.id == id(moved))
                .expect("in items")
                .placement = Some(placement.get());
            let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));
            expect_that!(order(&ranked)[0], eq(id(moved)), "round {round}");
        }
    }

    #[gtest]
    fn placing_above_an_unplaced_top_item_goes_a_tenth_past_it() {
        let items = [item(1, -10), item(2, -5)];
        let top_score = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0))[0].score;

        let placement = placement_for(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &items,
            &items[1],
            id(1),
            PlaceSide::Above,
            day(0),
        )
        .expect("placeable");

        let unplaced_score = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0))
            .iter()
            .find(|r| r.item_id == id(2))
            .expect("ranked")
            .score;
        expect_that!(
            unplaced_score * placement.get(),
            near(top_score * 1.1, top_score * 1e-9)
        );
    }

    #[gtest]
    fn a_multiplier_outside_the_range_is_refused() {
        let mut items = vec![item(1, -10), item(2, -5)];
        // The anchor carries a huge multiplier, so the item's multiplier to get past it is far over the range.
        items[0].placement = Some(1e13);

        let placed = placement_for(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &items,
            &items[1],
            id(1),
            PlaceSide::Above,
            day(0),
        );

        expect_that!(placed, err(eq(PlaceError::OutOfRange)));
    }

    #[gtest]
    fn the_anchor_must_be_another_ranked_item() {
        let items = aged();
        let policy = HeapPolicy::default();

        for anchor in [id(5), id(99)] {
            let placed = placement_for(
                CURRENT_FORMULA,
                &policy,
                &[],
                &[],
                &items,
                &items[4],
                anchor,
                PlaceSide::Above,
                day(0),
            );
            expect_that!(placed, err(eq(PlaceError::AnchorNotRanked)), "{anchor:?}");
        }
    }

    #[gtest]
    fn the_item_must_be_ranked() {
        let items = aged();

        let placed = placement_for(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &items[..4],
            &items[4],
            id(1),
            PlaceSide::Above,
            day(0),
        );

        expect_that!(placed, err(eq(PlaceError::ItemNotRanked)));
    }

    #[gtest]
    fn a_zero_score_keeps_the_multiplier_finite() {
        let items = aged();

        let placement = placement_for(
            CURRENT_FORMULA,
            &all_off(),
            &[],
            &[],
            &items,
            &items[4],
            id(1),
            PlaceSide::Above,
            day(0),
        );

        expect_that!(placement, ok(anything()));
    }

    fn position_in(order: &[ItemId], item: ItemId) -> usize {
        order.iter().position(|id| *id == item).expect("ranked")
    }

    #[gtest]
    fn older_items_rank_first_when_otherwise_equal() {
        let items = [item(1, 0), item(2, -10), item(3, -5)];

        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0));

        expect_that!(
            order(&ranked),
            elements_are![eq(&items[1].id), eq(&items[2].id), eq(&items[0].id)]
        );
        expect_that!(
            ranked.iter().map(|r| r.position).collect::<Vec<_>>(),
            elements_are![eq(&1), eq(&2), eq(&3)]
        );
    }

    #[gtest]
    fn the_score_is_what_the_order_is_by() {
        let items = [item(1, 0), item(2, -10), item(3, -5)];

        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0));

        expect_that!(ranked.windows(2).all(|pair| pair[0].score > pair[1].score), eq(true));
    }

    #[gtest]
    fn small_high_impact_beats_large_same_impact() {
        let small = ItemForRanking {
            effort: Some(Size::S),
            impact: Some(Size::L),
            ..item(1, 0)
        };
        let large = ItemForRanking {
            effort: Some(Size::Xl),
            impact: Some(Size::L),
            ..item(2, 0)
        };

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[large, small],
            day(0),
        );

        expect_that!(order(&ranked), elements_are![eq(&small.id), eq(&large.id)]);
    }

    #[gtest]
    fn overdue_deadline_outranks_old_age() {
        let old = item(1, -60);
        let overdue = ItemForRanking {
            due: Some(Due {
                at: day(-2),
                firm: true,
            }),
            ..item(2, 0)
        };

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[old, overdue],
            day(0),
        );

        expect_that!(order(&ranked), elements_are![eq(&overdue.id), eq(&old.id)]);
        expect_that!(ranked[0].contributors[0].label, eq("Overdue by 2 days"));
        expect_that!(ranked[0].contributors[0].factor, eq(Factor::Deadline));
    }

    #[gtest]
    fn raising_the_deadline_weight_lifts_a_near_deadline_above_age() {
        let old = item(1, -60);
        let soon = ItemForRanking {
            due: Some(Due { at: day(1), firm: true }),
            ..item(2, 0)
        };
        let heavy = HeapPolicy {
            deadline_weight: Weight::parse(100).expect("valid"),
            ..HeapPolicy::default()
        };

        let by_default = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &[old, soon], day(0));
        let by_deadline = rank(CURRENT_FORMULA, &heavy, &[], &[], &[old, soon], day(0));

        expect_that!(order(&by_default), elements_are![eq(&old.id), eq(&soon.id)]);
        expect_that!(order(&by_deadline), elements_are![eq(&soon.id), eq(&old.id)]);
    }

    #[gtest]
    fn exact_deadline_outranks_the_same_loose_date_once_past() {
        let firm = ItemForRanking {
            due: Some(Due {
                at: day(-7),
                firm: true,
            }),
            ..item(1, 0)
        };
        let loose = ItemForRanking {
            due: Some(Due {
                at: day(-7),
                firm: false,
            }),
            ..item(2, 0)
        };

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[loose, firm],
            day(0),
        );

        expect_that!(order(&ranked), elements_are![eq(&firm.id), eq(&loose.id)]);
    }

    /// The gaps of an item ranked second, behind a top item with everything set.
    fn held_back_by(policy: &HeapPolicy, second: ItemForRanking<'static>) -> Vec<HeldBack> {
        let top = ItemForRanking {
            need: Need::Critical,
            effort: Some(Size::S),
            impact: Some(Size::Xl),
            due: Some(Due { at: day(1), firm: true }),
            ..item(1, -100)
        };
        let ranked = rank(CURRENT_FORMULA, policy, &[], &[], &[top, second], day(0));
        assert_eq!(ranked[0].item_id, top.id);
        ranked[1].held_back_by.clone()
    }

    /// An item with nothing unset and an expected need.
    fn complete(n: u128) -> ItemForRanking<'static> {
        ItemForRanking {
            effort: Some(Size::M),
            impact: Some(Size::M),
            due: Some(Due {
                at: day(5),
                firm: false,
            }),
            ..item(n, 0)
        }
    }

    fn gap(gap: Gap, label: &str) -> HeldBack {
        HeldBack {
            gap,
            label: label.to_owned(),
        }
    }

    #[gtest]
    fn an_idea_or_nice_to_have_need_holds_an_item_back() {
        let idea = ItemForRanking {
            need: Need::Idea,
            ..complete(2)
        };
        let nice = ItemForRanking {
            need: Need::NiceToHave,
            ..complete(2)
        };

        expect_that!(
            held_back_by(&HeapPolicy::default(), idea),
            elements_are![eq(&gap(Gap::Need, "Need: Idea"))]
        );
        expect_that!(
            held_back_by(&HeapPolicy::default(), nice),
            elements_are![eq(&gap(Gap::Need, "Need: Nice to have"))]
        );
    }

    #[gtest]
    fn expected_and_critical_needs_and_a_set_due_and_sizes_hold_nothing_back() {
        let critical = ItemForRanking {
            need: Need::Critical,
            ..complete(2)
        };
        let past_exact = ItemForRanking {
            due: Some(Due {
                at: day(-3),
                firm: true,
            }),
            ..complete(2)
        };

        expect_that!(held_back_by(&HeapPolicy::default(), complete(2)), is_empty());
        expect_that!(held_back_by(&HeapPolicy::default(), critical), is_empty());
        expect_that!(held_back_by(&HeapPolicy::default(), past_exact), is_empty());
    }

    #[gtest]
    fn no_due_date_holds_an_item_back() {
        let undated = ItemForRanking {
            due: None,
            ..complete(2)
        };

        expect_that!(
            held_back_by(&HeapPolicy::default(), undated),
            elements_are![eq(&gap(Gap::Due, "No due date"))]
        );
    }

    #[gtest]
    fn unset_sizes_hold_an_item_back_in_the_words_of_what_is_missing() {
        let no_effort = ItemForRanking {
            effort: None,
            ..complete(2)
        };
        let no_impact = ItemForRanking {
            impact: None,
            ..complete(2)
        };
        let neither = ItemForRanking {
            effort: None,
            impact: None,
            ..complete(2)
        };

        expect_that!(
            held_back_by(&HeapPolicy::default(), no_effort),
            elements_are![eq(&gap(Gap::Size, "Effort not set, counts as XL"))]
        );
        expect_that!(
            held_back_by(&HeapPolicy::default(), no_impact),
            elements_are![eq(&gap(Gap::Size, "Impact not set, counts as S"))]
        );
        expect_that!(
            held_back_by(&HeapPolicy::default(), neither),
            elements_are![eq(&gap(Gap::Size, "Effort and impact not set"))]
        );
    }

    #[gtest]
    fn a_factor_with_weight_zero_never_holds_an_item_back() {
        let bare = ItemForRanking {
            need: Need::Idea,
            ..item(2, 0)
        };
        let off = Weight::parse(0).expect("valid");
        // Need also scales the age factor, so it counts while either weight is above 0.
        let no_need = HeapPolicy {
            need_weight: off,
            ..HeapPolicy::default()
        };
        let no_need_or_age = HeapPolicy {
            need_weight: off,
            age_weight: off,
            ..HeapPolicy::default()
        };
        let no_deadline = HeapPolicy {
            deadline_weight: off,
            ..HeapPolicy::default()
        };
        let no_value = HeapPolicy {
            value_weight: off,
            tags_weight: off,
            ..HeapPolicy::default()
        };

        expect_that!(
            held_back_by(&no_need, bare),
            elements_are![
                eq(&gap(Gap::Need, "Need: Idea")),
                eq(&gap(Gap::Due, "No due date")),
                eq(&gap(Gap::Size, "Effort and impact not set"))
            ]
        );
        expect_that!(
            held_back_by(&no_need_or_age, bare),
            elements_are![
                eq(&gap(Gap::Due, "No due date")),
                eq(&gap(Gap::Size, "Effort and impact not set"))
            ]
        );
        expect_that!(
            held_back_by(&no_deadline, bare),
            elements_are![
                eq(&gap(Gap::Need, "Need: Idea")),
                eq(&gap(Gap::Size, "Effort and impact not set"))
            ]
        );
        expect_that!(
            held_back_by(&no_value, bare),
            elements_are![eq(&gap(Gap::Need, "Need: Idea")), eq(&gap(Gap::Due, "No due date"))]
        );
        expect_that!(held_back_by(&all_off(), bare), is_empty());
    }

    #[gtest]
    fn gaps_come_in_a_fixed_order() {
        let bare = ItemForRanking {
            need: Need::Idea,
            ..item(2, 0)
        };

        expect_that!(
            held_back_by(&HeapPolicy::default(), bare),
            elements_are![
                eq(&gap(Gap::Need, "Need: Idea")),
                eq(&gap(Gap::Due, "No due date")),
                eq(&gap(Gap::Size, "Effort and impact not set"))
            ]
        );
    }

    #[gtest]
    fn a_blocker_ranked_by_what_it_blocks_has_no_gaps() {
        let blocked = ItemForRanking {
            need: Need::Critical,
            effort: Some(Size::S),
            impact: Some(Size::Xl),
            due: Some(Due { at: day(1), firm: true }),
            blocked_by: Some(id(1)),
            ..item(2, 0)
        };
        let blocker = item(1, 0);

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[blocker, blocked],
            day(0),
        );

        expect_that!(order(&ranked), elements_are![eq(&blocker.id), eq(&blocked.id)]);
        expect_that!(ranked[0].held_back_by, is_empty());
    }

    #[gtest]
    fn zero_weights_leave_creation_order() {
        let policy = all_off();
        let items = [item(2, 0), item(1, 0)];

        let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(1));

        expect_that!(order(&ranked), elements_are![eq(&items[1].id), eq(&items[0].id)]);
        expect_that!(ranked[0].contributors, is_empty());
    }

    #[gtest]
    fn a_blocker_ranks_above_what_it_blocks() {
        let blocked = ItemForRanking {
            title: "Ship release",
            due: Some(Due {
                at: day(-2),
                firm: true,
            }),
            blocked_by: Some(id(1)),
            ..item(2, 0)
        };
        let blocker = item(1, 0);
        let middle = item(3, -30);

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[middle, blocked, blocker],
            day(0),
        );

        expect_that!(
            order(&ranked),
            elements_are![eq(&blocker.id), eq(&blocked.id), eq(&middle.id)]
        );
        expect_that!(ranked[0].contributors[0].factor, eq(Factor::Blocks));
        expect_that!(ranked[0].contributors[0].label, eq("Blocks “Ship release”"));
    }

    #[gtest]
    fn inheritance_carries_through_chains() {
        // 1 blocks 2, which blocks 3; only 3 is urgent.
        let urgent = ItemForRanking {
            title: "Urgent",
            due: Some(Due {
                at: day(-5),
                firm: true,
            }),
            blocked_by: Some(id(2)),
            ..item(3, 0)
        };
        let middle = ItemForRanking {
            title: "Middle",
            blocked_by: Some(id(1)),
            ..item(2, 0)
        };
        let root = item(1, 0);
        let other = item(4, -60);

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[other, urgent, middle, root],
            day(0),
        );

        expect_that!(
            order(&ranked),
            elements_are![eq(&root.id), eq(&middle.id), eq(&urgent.id), eq(&other.id)]
        );
        expect_that!(ranked[0].contributors[0].label, eq("Blocks “Middle”"));
    }

    #[gtest]
    fn a_blocker_wins_a_tie_with_what_it_blocks() {
        let policy = all_off();
        // The blocked item is older, so without the tie-break it would come first.
        let blocked = ItemForRanking {
            blocked_by: Some(id(2)),
            ..item(1, -10)
        };
        let blocker = item(2, 0);

        let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &[blocked, blocker], day(0));

        expect_that!(order(&ranked), elements_are![eq(&blocker.id), eq(&blocked.id)]);
    }

    #[gtest]
    fn a_cycle_in_stored_data_still_ranks_every_item() {
        let a = ItemForRanking {
            blocked_by: Some(id(2)),
            ..item(1, 0)
        };
        let b = ItemForRanking {
            blocked_by: Some(id(1)),
            ..item(2, 0)
        };

        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &[a, b], day(0));

        expect_that!(ranked.len(), eq(2));
    }

    #[gtest]
    fn a_blocker_outside_the_ranked_items_is_ignored() {
        let blocked = ItemForRanking {
            blocked_by: Some(id(99)),
            ..item(1, 0)
        };

        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &[blocked], day(0));

        expect_that!(order(&ranked), elements_are![eq(&blocked.id)]);
        expect_that!(
            ranked[0].contributors.iter().map(|c| c.factor).collect::<Vec<_>>(),
            not(contains(eq(&Factor::Blocks)))
        );
    }

    #[gtest]
    fn a_critical_item_outranks_a_bigger_win_nobody_is_waiting_for() {
        let critical = ItemForRanking {
            need: Need::Critical,
            effort: Some(Size::M),
            impact: Some(Size::S),
            ..item(1, 0)
        };
        let win = ItemForRanking {
            need: Need::NiceToHave,
            effort: Some(Size::S),
            impact: Some(Size::Xl),
            ..item(2, -30)
        };

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[win, critical],
            day(0),
        );

        expect_that!(order(&ranked), elements_are![eq(&critical.id), eq(&win.id)]);
        expect_that!(ranked[0].contributors[0].factor, eq(Factor::Need));
        expect_that!(ranked[0].contributors[0].label, eq("Need: Critical"));
    }

    #[gtest]
    fn an_old_idea_stays_below_fresh_work_someone_expects() {
        let idea = ItemForRanking {
            need: Need::Idea,
            ..item(1, -365)
        };
        let expected = item(2, -1);

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[],
            &[idea, expected],
            day(0),
        );

        expect_that!(order(&ranked), elements_are![eq(&expected.id), eq(&idea.id)]);
    }

    fn reminder(created_day: i64, arrives_day: i64) -> Item {
        use crate::handle::ItemKey;
        use crate::item::{Kind, NewItem, Title};
        use crate::{HeapId, UserId};

        let fields = NewItem {
            kind: Kind::Reminder,
            title: Title::parse("Renew the domain").expect("valid"),
            description: None,
            need: Need::Expected,
            effort: None,
            impact: None,
            due: None,
            arrives_at: Some(day(arrives_day)),
            tags: Default::default(),
            parameters: BTreeMap::new(),
            origin: None,
            blocked_by: None,
        };
        Item::new(
            id(1),
            HeapId::from_uuid(Uuid::nil()),
            ItemKey::parse("k3x9a").expect("valid"),
            fields,
            UserId::from_uuid(Uuid::nil()),
            day(created_day),
        )
    }

    #[gtest]
    fn a_reminders_age_counts_from_its_date_not_its_creation() {
        let reminder = reminder(-90, -3);

        let input = ItemForRanking::from(&reminder);
        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &[input], day(0));

        expect_that!(input.waiting_since, eq(day(-3)));
        let age = ranked[0]
            .contributors
            .iter()
            .find(|c| c.factor == Factor::Age)
            .map(|c| c.label.clone());
        expect_that!(age.unwrap_or_default(), starts_with("Waiting 3 days"));
    }

    #[gtest]
    fn need_sets_how_fast_an_item_ages() {
        // With need's own factor off, only the aging rate tells them apart: same age, different needs.
        let policy = HeapPolicy {
            need_weight: Weight::parse(0).expect("valid"),
            ..HeapPolicy::default()
        };
        let items = Need::ALL.map(|need| ItemForRanking {
            need,
            ..item(need as u128 + 1, -60)
        });

        let ranked = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));

        expect_that!(
            order(&ranked),
            elements_are![eq(&items[3].id), eq(&items[2].id), eq(&items[1].id), eq(&items[0].id)]
        );
        expect_that!(
            ranked[0].contributors[0].label,
            eq("Waiting 8 weeks (critical, ages fast)")
        );
        expect_that!(
            ranked[3].contributors[0].label,
            eq("Waiting 8 weeks (idea, ages slowly)")
        );
    }

    #[gtest]
    fn an_idea_has_no_need_contributor() {
        let idea = ItemForRanking {
            need: Need::Idea,
            ..item(1, -10)
        };

        let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &[idea], day(0));

        expect_that!(
            ranked[0].contributors.iter().map(|c| c.factor).collect::<Vec<_>>(),
            not(contains(eq(&Factor::Need)))
        );
    }

    /// A "Customer" parameter with `weight` and one option per label, numbered from 51 in order.
    fn customer(weight: u16, labels: &[&str]) -> crate::parameter::Parameter {
        use crate::parameter::{NewParameter, OptionLabel, ParameterName, ParameterOption, Weight};
        let options = (51..).zip(labels).map(|(n, label)| ParameterOption {
            id: option_id(n),
            label: OptionLabel::parse(label).expect("valid"),
        });
        crate::parameter::Parameter::new(
            ParameterId::from_uuid(Uuid::from_u128(50)),
            crate::parameter::ParameterOwner::Heap(crate::HeapId::from_uuid(Uuid::nil())),
            NewParameter {
                name: ParameterName::parse("Customer").expect("valid"),
                weight: Weight::parse(weight.into()).expect("valid"),
                options: options.collect(),
                tags: std::collections::BTreeSet::new(),
            },
            day(0),
        )
        .expect("valid")
    }

    fn option_id(n: u128) -> crate::OptionId {
        crate::OptionId::from_uuid(Uuid::from_u128(n))
    }

    #[gtest]
    fn a_parameter_ranks_its_first_option_highest_and_explains_it() {
        let customer = customer(50, &["Enterprise", "Free"]);
        let enterprise = BTreeMap::from([(customer.id, option_id(51))]);
        let free = BTreeMap::from([(customer.id, option_id(52))]);
        let big = ItemForRanking {
            parameters: &enterprise,
            ..item(1, 0)
        };
        let small = ItemForRanking {
            parameters: &free,
            ..item(2, -20)
        };
        let unset = item(3, -20);

        let ranked = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            std::slice::from_ref(&customer),
            &[],
            &[unset, small, big],
            day(0),
        );
        let archived = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[customer.archive(day(0)).expect("changed")],
            &[],
            &[unset, small, big],
            day(0),
        );

        expect_that!(ranked[0].item_id, eq(big.id));
        expect_that!(ranked[0].contributors[0].factor, eq(Factor::Parameter));
        expect_that!(ranked[0].contributors[0].label, eq("Customer: Enterprise"));
        expect_that!(archived[0].item_id, not(eq(big.id)));
    }

    #[gtest]
    fn a_single_option_or_a_zero_weight_adds_nothing() {
        let single = customer(50, &["Enterprise"]);
        let weightless = customer(0, &["Enterprise", "Free"]);
        let values = BTreeMap::from([(single.id, option_id(51))]);
        let set = ItemForRanking {
            parameters: &values,
            ..item(1, 0)
        };

        for parameter in [single, weightless] {
            let ranked = rank(
                CURRENT_FORMULA,
                &HeapPolicy::default(),
                &[parameter],
                &[],
                &[set, item(2, 0)],
                day(0),
            );

            expect_that!(
                ranked[0].contributors.iter().map(|c| c.factor).collect::<Vec<_>>(),
                not(contains(eq(&Factor::Parameter)))
            );
        }
    }

    fn tag(n: u128, name: &str) -> Tag {
        Tag::new(
            TagId::from_uuid(Uuid::from_u128(n)),
            crate::tag::TagOwner::Heap(crate::HeapId::from_uuid(Uuid::nil())),
            crate::tag::NewTag {
                name: crate::tag::TagName::parse(name).expect("valid"),
                description: None,
                color: None,
            },
            crate::tag::TagColor::Blue,
            day(0),
        )
    }

    fn tagged(n: u128, tags: &'static BTreeSet<TagId>) -> ItemForRanking<'static> {
        ItemForRanking { tags, ..item(n, 0) }
    }

    fn with_tags_weight(weight: i64) -> HeapPolicy {
        HeapPolicy {
            tags_weight: Weight::parse(weight).expect("valid"),
            ..HeapPolicy::default()
        }
    }

    #[gtest]
    fn the_top_tag_lifts_an_item_and_the_bottom_tag_holds_it_back() {
        let (billing, infra, docs) = (tag(1, "billing"), tag(2, "infra"), tag(3, "docs"));
        let top = BTreeSet::from([billing.id]);
        let bottom = BTreeSet::from([docs.id]);
        let lifted = tagged(1, Box::leak(Box::new(top)));
        let lowered = tagged(2, Box::leak(Box::new(bottom)));
        let plain = item(3, 0);
        let tag_order = [&billing, &infra, &docs];

        let ranked = rank(
            CURRENT_FORMULA,
            &with_tags_weight(30),
            &[],
            &tag_order,
            &[plain, lowered, lifted],
            day(0),
        );

        expect_that!(
            order(&ranked),
            elements_are![eq(&lifted.id), eq(&plain.id), eq(&lowered.id)]
        );
        expect_that!(ranked[0].contributors[0].factor, eq(Factor::Tags));
        expect_that!(ranked[0].contributors[0].label, eq("Tagged billing"));
        expect_that!(ranked[2].held_back_by, contains(eq(&gap(Gap::Tags, "Tagged docs"))));
        expect_that!(
            ranked[1].held_back_by.iter().map(|g| g.gap).collect::<Vec<_>>(),
            not(contains(eq(&Gap::Tags)))
        );
    }

    #[gtest]
    fn the_tags_gap_comes_after_the_other_gaps() {
        let (billing, docs) = (tag(1, "billing"), tag(2, "docs"));
        let bottom = BTreeSet::from([docs.id]);
        let idea = ItemForRanking {
            need: Need::Idea,
            tags: Box::leak(Box::new(bottom)),
            ..item(2, 0)
        };

        let gaps = held_back_by_tags(&with_tags_weight(30), &[&billing, &docs], idea);

        expect_that!(
            gaps.iter().map(|g| g.gap).collect::<Vec<_>>(),
            elements_are![eq(&Gap::Need), eq(&Gap::Due), eq(&Gap::Size), eq(&Gap::Tags)]
        );
    }

    /// The gaps of an item ranked second, behind a top item with everything set.
    fn held_back_by_tags(policy: &HeapPolicy, order: &[&Tag], second: ItemForRanking<'static>) -> Vec<HeldBack> {
        let top = ItemForRanking {
            need: Need::Critical,
            effort: Some(Size::S),
            impact: Some(Size::Xl),
            due: Some(Due { at: day(1), firm: true }),
            ..item(1, -100)
        };
        let ranked = rank(CURRENT_FORMULA, policy, &[], order, &[top, second], day(0));
        ranked
            .into_iter()
            .find(|r| r.item_id == second.id)
            .expect("ranked")
            .held_back_by
    }

    #[gtest]
    fn an_item_scores_by_its_highest_ranked_tag_and_ignores_unranked_ones() {
        let (billing, infra, docs) = (tag(1, "billing"), tag(2, "infra"), tag(3, "docs"));
        let tag_order = [&billing, &infra, &docs];
        let both = tagged(1, Box::leak(Box::new(BTreeSet::from([billing.id, docs.id]))));
        let only_top = tagged(2, Box::leak(Box::new(BTreeSet::from([billing.id]))));
        let unranked = tagged(
            3,
            Box::leak(Box::new(BTreeSet::from([TagId::from_uuid(Uuid::from_u128(99))]))),
        );
        let unranked_and_bottom = tagged(
            4,
            Box::leak(Box::new(BTreeSet::from([
                TagId::from_uuid(Uuid::from_u128(99)),
                docs.id,
            ]))),
        );
        let plain = item(5, 0);

        let ranked = rank(
            CURRENT_FORMULA,
            &with_tags_weight(30),
            &[],
            &tag_order,
            &[both, only_top, unranked, unranked_and_bottom, plain],
            day(0),
        );
        let score = |item: ItemForRanking<'_>| ranked[position_of(&ranked, item.id)].score;

        expect_that!(score(both), eq(score(only_top)));
        expect_that!(score(unranked), eq(score(plain)));
        expect_that!(score(unranked_and_bottom), lt(score(plain)));
    }

    #[gtest]
    fn a_single_ranked_tag_scores_as_the_top() {
        let billing = tag(1, "billing");
        let with = tagged(1, Box::leak(Box::new(BTreeSet::from([billing.id]))));

        let ranked = rank(
            CURRENT_FORMULA,
            &with_tags_weight(30),
            &[],
            &[&billing],
            &[item(2, 0), with],
            day(0),
        );

        expect_that!(ranked[0].item_id, eq(with.id));
        expect_that!(ranked[0].contributors[0].label, eq("Tagged billing"));
    }

    #[gtest]
    fn a_tag_in_the_middle_of_the_order_neither_lifts_nor_holds_back() {
        let (a, b, c) = (tag(1, "a"), tag(2, "b"), tag(3, "c"));
        let middle = tagged(1, Box::leak(Box::new(BTreeSet::from([b.id]))));
        let plain = item(2, -1);

        let ranked = rank(
            CURRENT_FORMULA,
            &with_tags_weight(30),
            &[],
            &[&a, &b, &c],
            &[middle, plain],
            day(0),
        );

        expect_that!(
            ranked
                .iter()
                .flat_map(|r| r.contributors.iter().map(|c| c.factor))
                .collect::<Vec<_>>(),
            not(contains(eq(&Factor::Tags)))
        );
        expect_that!(
            ranked
                .iter()
                .flat_map(|r| r.held_back_by.iter().map(|g| g.gap))
                .collect::<Vec<_>>(),
            not(contains(eq(&Gap::Tags)))
        );
    }

    #[gtest]
    fn with_the_tags_weight_at_zero_the_order_is_the_one_without_tags() {
        let (billing, docs) = (tag(1, "billing"), tag(2, "docs"));
        let top = tagged(1, Box::leak(Box::new(BTreeSet::from([billing.id]))));
        let bottom = ItemForRanking {
            tags: Box::leak(Box::new(BTreeSet::from([docs.id]))),
            ..item(2, -5)
        };
        let items = [top, bottom, item(3, -10), item(4, 0)];

        let with_order = rank(
            CURRENT_FORMULA,
            &HeapPolicy::default(),
            &[],
            &[&billing, &docs],
            &items,
            day(0),
        );
        let without = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0));

        expect_that!(with_order, eq(&without));
    }

    fn arb_size() -> impl Strategy<Value = Option<Size>> {
        prop::option::of(prop::sample::select(Size::ALL.to_vec()))
    }

    fn arb_need() -> impl Strategy<Value = Need> {
        prop::sample::select(Need::ALL.to_vec())
    }

    fn arb_item() -> impl Strategy<Value = ItemForRanking<'static>> {
        (
            any::<u128>(),
            -400i64..0,
            arb_need(),
            arb_size(),
            arb_size(),
            prop::option::of((-60i64..400, any::<bool>())),
        )
            .prop_map(|(id, created, need, effort, impact, due)| ItemForRanking {
                id: ItemId::from_uuid(Uuid::from_u128(id)),
                title: "Item",
                waiting_since: day(created),
                need,
                effort,
                impact,
                due: due.map(|(d, firm)| Due { at: day(d), firm }),
                blocked_by: None,
                parameters: &NO_VALUES,
                tags: &NO_TAGS,
                placement: None,
            })
    }

    /// Items where each may wait for an earlier one, which can't form a cycle.
    fn arb_forest() -> impl Strategy<Value = Vec<ItemForRanking<'static>>> {
        prop::collection::vec((arb_item(), prop::option::of(any::<prop::sample::Index>())), 1..40).prop_map(|entries| {
            let ids: Vec<ItemId> = entries.iter().map(|(item, _)| item.id).collect();
            entries
                .into_iter()
                .enumerate()
                .map(|(i, (item, blocker))| ItemForRanking {
                    blocked_by: blocker.filter(|_| i > 0).map(|b| ids[b.index(i)]),
                    ..item
                })
                .collect()
        })
    }

    proptest! {
        #[test]
        fn ranking_ignores_input_order(mut items in prop::collection::vec(arb_item(), 0..40)) {
            let policy = HeapPolicy::default();
            let first = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));
            items.reverse();
            let second = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));
            prop_assert_eq!(first, second);
        }

        #[test]
        fn editing_one_item_keeps_the_others_in_order(
            items in prop::collection::vec(arb_item(), 2..40),
            effort in arb_size(),
            index in any::<prop::sample::Index>(),
        ) {
            let policy = HeapPolicy::default();
            let edited_at = index.index(items.len());
            let mut edited = items.clone();
            edited[edited_at].effort = effort;
            let edited_id = items[edited_at].id;
            let without = |ranked: Vec<RankedItem>| -> Vec<ItemId> {
                ranked.into_iter().map(|r| r.item_id).filter(|id| *id != edited_id).collect()
            };

            let before = without(rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0)));
            let after = without(rank(CURRENT_FORMULA, &policy, &[], &[], &edited, day(0)));

            prop_assert_eq!(before, after);
        }

        #[test]
        fn raising_an_items_need_never_moves_it_down(
            items in prop::collection::vec(arb_item(), 1..40),
            index in any::<prop::sample::Index>(),
        ) {
            let policy = HeapPolicy::default();
            let raised_at = index.index(items.len());
            let mut raised = items.clone();
            raised[raised_at].need = Need::Critical;
            let id = items[raised_at].id;

            let before = position_of(&rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0)), id);
            let after = position_of(&rank(CURRENT_FORMULA, &policy, &[], &[], &raised, day(0)), id);

            prop_assert!(after <= before);
        }

        #[test]
        fn an_item_blocking_another_never_ranks_below_it(items in arb_forest()) {
            let ranked = rank(CURRENT_FORMULA, &HeapPolicy::default(), &[], &[], &items, day(0));
            for item in &items {
                if let Some(blocker) = item.blocked_by {
                    prop_assert!(position_of(&ranked, blocker) < position_of(&ranked, item.id));
                }
            }
        }

        #[test]
        fn ranking_with_blockers_ignores_input_order(mut items in arb_forest()) {
            let policy = HeapPolicy::default();
            let first = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));
            items.reverse();
            let second = rank(CURRENT_FORMULA, &policy, &[], &[], &items, day(0));
            prop_assert_eq!(first, second);
        }
    }
}
