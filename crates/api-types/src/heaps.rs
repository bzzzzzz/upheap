//! Heaps: reading, renaming, archiving and unarchiving them, and writing their context.

use domain::heap::{HeapLink, HeapPolicy};
use domain::permission::HeapAction;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::common::double_option;
use crate::parameters::ParameterDto;

/// An action the caller can take on a heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = HeapAction)]
pub enum HeapActionDto {
    Rename,
    Archive,
    Unarchive,
    /// Write the heap's context, on `PATCH` with `context`. Offered to admins while the heap is active.
    EditContext,
    /// Change the heap's links, on `PATCH` with `links`. Offered to admins while the heap is active.
    EditLinks,
    /// Change the heap's weights and its parameters' weights, on `PATCH …/weights`.
    EditWeights,
    /// Set whether agents prepare new notes, on `PATCH` with `agents_prepare`. Offered to admins while the heap is
    /// active.
    SetAgentsPrepare,
    /// Set your priority for the heap, on `PUT …/priority`. Offered to every role that may view the heap, archived
    /// or not.
    SetPriority,
    ViewHistory,
}

impl From<HeapAction> for HeapActionDto {
    fn from(action: HeapAction) -> Self {
        match action {
            HeapAction::Rename => Self::Rename,
            HeapAction::Archive => Self::Archive,
            HeapAction::Unarchive => Self::Unarchive,
            HeapAction::EditContext => Self::EditContext,
            HeapAction::EditLinks => Self::EditLinks,
            HeapAction::EditWeights => Self::EditWeights,
            HeapAction::SetAgentsPrepare => Self::SetAgentsPrepare,
            HeapAction::SetPriority => Self::SetPriority,
            HeapAction::ViewHistory => Self::ViewHistory,
        }
    }
}

/// How much each of the heap's own ranking factors counts. A factor's share is its weight out of the total of all
/// weights, parameters' included; `0` turns the factor off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = HeapWeights)]
pub struct HeapWeightsDto {
    /// 0 to 100. The weight of need.
    pub need: u16,
    /// 0 to 100. The weight of how long an item has waited.
    pub age: u16,
    /// 0 to 100. The weight of the due date.
    pub deadline: u16,
    /// 0 to 100. The weight of value per effort: effort and impact count together as one factor.
    pub value: u16,
    /// 0 to 100. The weight of the heap's tag order.
    // Decoding tolerates an older server that doesn't send it; every response of this server does.
    #[serde(default)]
    pub tags: u16,
}

impl From<&HeapPolicy> for HeapWeightsDto {
    fn from(policy: &HeapPolicy) -> Self {
        Self {
            need: policy.need_weight.get(),
            age: policy.age_weight.get(),
            deadline: policy.deadline_weight.get(),
            value: policy.value_weight.get(),
            tags: policy.tags_weight.get(),
        }
    }
}

/// A named place that may be useful for the heap's work: a repository, docs, a dashboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[schema(as = HeapLink)]
pub struct HeapLinkDto {
    /// 1 to 200 characters, one line. Unique within the heap.
    pub name: String,
    /// An absolute `http` or `https` address of up to 2,000 characters.
    pub url: String,
}

impl From<&HeapLink> for HeapLinkDto {
    fn from(link: &HeapLink) -> Self {
        Self {
            name: link.name().to_owned(),
            url: link.url().to_owned(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Heap)]
pub struct HeapDto {
    pub id: Uuid,
    pub team_id: Uuid,
    /// Unique within the team; the heap's path is `/teams/{team}/heaps/{slug}`.
    pub slug: String,
    pub name: String,
    /// What the project is, where its knowledge lives, where work is reviewed and what finishing a piece means, as
    /// written, in Markdown. `null` when nobody has written one.
    pub context: Option<String>,
    /// Named places useful for the heap's work, in the order saved. Empty when there are none. Set with `PATCH` and
    /// `links`.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub links: Vec<HeapLinkDto>,
    /// Whether every item added to the heap is sent to an agent to take it one stable state forward: a note to with
    /// context, a task to defined. Off for a new heap.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub agents_prepare: bool,
    /// The heap's tag order for ranking, the highest first: the tags that count in ranking, each once. Read-only
    /// here; admins set it with `PATCH …/weights`.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub tag_order: Vec<Uuid>,
    /// When it was archived, in UTC milliseconds; `null` while it is active. An archived heap is read-only.
    pub archived_at: Option<i64>,
    /// Items the heap's list shows by default, before filters: open and in progress ones, as the list's
    /// `unfiltered_count` with the default view.
    pub open_count: u32,
    /// The heap's ranking weights. Read-only here; admins set them with `PATCH …/weights`.
    pub weights: HeapWeightsDto,
    /// Your priority for this heap, 1 to 10: how its items compare with your other heaps' in the lists across heaps.
    /// Each person has their own; nobody else sees it. Set with `PUT …/priority`.
    // Decoding tolerates an older server that doesn't send it (as 1); every response of this server does, so the
    // schema says required.
    #[serde(default = "default_heap_priority")]
    #[schema(required = true)]
    pub priority: u8,
    /// Send back in `If-Match` when renaming or changing the context or weights.
    pub version: u32,
    /// The heap of the same team this one sits under; `null` for the team's root heap, the only one with no parent.
    /// Set with `PATCH` and `parent_id`.
    // Decoding tolerates an older server that doesn't send it (as the root); every response of this server does, so
    // the schema says required.
    #[serde(default)]
    #[schema(required = true)]
    pub parent_id: Option<Uuid>,
    /// The note this heap was made from (`POST /teams/{team}/heaps` with `origin_id`), in the heap's team. `null` for a
    /// heap that wasn't made from a note, and in lists, which don't look it up: one heap's own read does.
    #[serde(default)]
    #[schema(required = true)]
    pub origin: Option<crate::common::ItemOriginDto>,
    /// The Jira epic the heap is mirrored to; `null` without a link, and on a server with no Jira sync. Set with
    /// `PUT …/jira`.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub jira_link: Option<crate::jira::JiraLinkDto>,
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<HeapActionDto>,
}

/// A change to a heap. Leave a field out to keep it.
#[derive(Default, Serialize, Deserialize, ToSchema)]
#[schema(as = HeapPatchRequest)]
#[serde(deny_unknown_fields)]
pub struct HeapPatchDto {
    /// 1 to 100 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Lowercase letters, digits and single dashes, starting with a letter, 2 to 39 characters. Links with the old
    /// slug stop working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// At most 20,000 characters, trimmed; blank or `null` clears it. Needs an admin.
    #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, nullable)]
    pub context: Option<Option<String>>,
    /// The heap's whole new list of links, in order; `[]` clears them, and leaving it out keeps them. Needs an
    /// admin. Each name is 1 to 200 characters on one line and unique in the list; each address is an absolute
    /// `http` or `https` one of up to 2,000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<HeapLinkDto>>,
    /// Whether agents prepare new notes. Needs an admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_prepare: Option<bool>,
    /// The heap of the same team to put this one under. `null` is refused (`heap_needs_parent`) unless the heap is
    /// the team's root, which has no parent and so is unchanged. Needs an admin. The parent must be active, and not
    /// this heap or one under it.
    #[serde(default, deserialize_with = "double_option", skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Uuid>, nullable)]
    pub parent_id: Option<Option<Uuid>>,
}

/// Archiving a heap that has heaps under it.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ArchiveQuery {
    /// Archive the heaps under it with it, at every depth. Without it, a heap with active heaps under it is refused
    /// with `heap_has_descendants`, which lists them. Defaults to false.
    #[serde(default)]
    pub with_descendants: bool,
}

/// Which set a heap is added to.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AddAgentHeapQuery {
    /// The host name of one of your agents: the heap joins that agent's own heaps. The agent is made when it is new,
    /// and brought back when it was removed. Without it, or blank, the heap joins your default set.
    pub agent: Option<String>,
}

/// Taking a heap out of the agent's heaps when its items are held.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RemoveAgentHeapQuery {
    /// The host name of one of your agents: the heap is taken out of that agent's own heaps. Without it, or blank,
    /// out of your default set.
    pub agent: Option<String>,
    /// Take back the turns your agent holds in the heap (see the answer's `taken_back`), and go on. Without it, a
    /// heap where your agent holds items is not taken out. Defaults to false.
    #[serde(default)]
    pub take_back: bool,
}

/// Removing an agent when its items are held.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RemoveAgentQuery {
    /// Take back the turns your agent holds in its heaps (see the answer's `taken_back`), and go on. Without it, an
    /// agent holding items is not removed. Defaults to false.
    #[serde(default)]
    pub take_back: bool,
}

/// New weights for the heap and its parameters, saved together. Leave a weight out to keep it.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = HeapWeightsPatchRequest)]
pub struct HeapWeightsPatchDto {
    /// 0 to 100.
    #[schema(minimum = 0, maximum = 100)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<i64>,
    /// 0 to 100.
    #[schema(minimum = 0, maximum = 100)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<i64>,
    /// 0 to 100.
    #[schema(minimum = 0, maximum = 100)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<i64>,
    /// 0 to 100. Value per effort.
    #[schema(minimum = 0, maximum = 100)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<i64>,
    /// 0 to 100. The weight of the heap's tag order.
    #[schema(minimum = 0, maximum = 100)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<i64>,
    /// The heap's tags that count in ranking, the highest first, each once. Replaces the whole order; `[]` clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_order: Option<Vec<Uuid>>,
    /// Parameters of the heap in use whose weight changes, each listed once.
    #[serde(default)]
    pub parameters: Vec<ParameterWeightChangeDto>,
}

/// A new weight for one parameter, if it is still at `version`.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ParameterWeightChange)]
pub struct ParameterWeightChangeDto {
    pub id: Uuid,
    /// 0 to 100.
    #[schema(minimum = 0, maximum = 100)]
    pub weight: i64,
    /// The parameter's `version` as the client last saw it.
    pub version: u32,
}

/// The heap and its parameters in use after a weights save.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = HeapWeightsResult)]
pub struct HeapWeightsResultDto {
    pub heap: HeapDto,
    /// The heap's parameters in use, by name, with their new versions: what `GET …/parameters` lists as
    /// `parameters`.
    pub parameters: Vec<ParameterDto>,
}

/// Your priority for a heap.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = HeapPriorityRequest)]
pub struct HeapPriorityRequestDto {
    /// 1 to 10.
    #[schema(minimum = 1, maximum = 10)]
    pub priority: i64,
}

/// The heap priority of a heap nobody has set one for, for decoding a response from a server that has none.
pub fn default_heap_priority() -> u8 {
    domain::heap::HeapPriority::DEFAULT.get()
}
