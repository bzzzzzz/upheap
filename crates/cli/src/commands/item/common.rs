//! What the item commands share: the calls on one item, finding the item a command names, due times from flags,
//! and the words and cells that show an item.

use api_types::common::DueInputDto;
use api_types::common::{ItemDto, SizeDto};
use api_types::due_choices::DueChoicesDto;
use api_types::items::ItemToStepDto;
use api_types::parameters::ParameterListDto;
use api_types::tags::{CreateTagDto, TagDto};
use api_types::turns::{AgentStateDto, SendToAgentDto};
use api_types::waiting::ItemHeapDto;
use domain::tag::TagName;
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::client::{ApiClient, ClientError, Credential, Fetched, NO_QUERY};
use crate::commands::UsageError;
use crate::commands::heap_api::{HeapApi, is_not_found, named_heap, resolve_heap_handle};
use crate::lookup::{DueWhen, HeapHandle, HeapName, ItemName, due_on, find_option, find_parameter, match_due_choice};
use crate::output::{Cell, Tone};
use crate::{App, CliError};

impl HeapApi<'_> {
    /// The item with `key`, which the user typed as `typed`. A `404` is the item not being there, or the heap not
    /// being the caller's, which the server doesn't tell apart.
    pub async fn get_item(&self, typed: &str, key: &str) -> Result<Fetched<ItemDto>, CliError> {
        match self.client.get(&self.path(&["items", key]), NO_QUERY, self.token).await {
            Ok(item) => Ok(item),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(CliError::NoSuchItem {
                name: typed.to_owned(),
                heap: self.heap.to_string(),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `POST` of `body` to `action` of the item with `key`, which is at `version`. A refusal is reported like
    /// [`patch_item`](Self::patch_item)'s.
    pub async fn post_item_action(
        &self,
        key: &str,
        action: &str,
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<ItemDto>, CliError> {
        match self
            .client
            .post_at_version(&self.path(&["items", key, action]), body, version, self.token)
            .await
        {
            Ok(item) => Ok(item),
            Err(source @ ClientError::Problem { .. }) if is_stale_or_closed(&source) => Err(CliError::ItemRefused {
                name: format!("{}/{key}", self.heap),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `DELETE` of the item with `key`'s `place`, which is at `version`: take its place by hand away. A refusal is
    /// reported like [`post_item_action`](Self::post_item_action)'s.
    pub async fn reset_item_placement(&self, key: &str, version: u32) -> Result<Fetched<ItemDto>, CliError> {
        match self
            .client
            .delete_at_version(&self.path(&["items", key, "place"]), version, self.token)
            .await
        {
            Ok(item) => Ok(item),
            Err(source @ ClientError::Problem { .. }) if is_stale_or_closed(&source) => Err(CliError::ItemRefused {
                name: format!("{}/{key}", self.heap),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `POST` to the item with `key`'s `became`: close the note as became. It says what the note should end up as, so
    /// it takes no version. A `404` is reported like [`get_item`](Self::get_item)'s.
    pub async fn became_item(&self, typed: &str, key: &str) -> Result<Fetched<ItemDto>, CliError> {
        let became = self
            .client
            .post(
                &self.path(&["items", key, "became"]),
                &serde_json::json!({}),
                self.token,
            )
            .await;
        self.named_if_missing(typed, became)
    }

    /// `POST` of `body` to the item with `key`'s `turn`: send it to an agent. It takes no version. A `404` is reported
    /// like [`get_item`](Self::get_item)'s.
    pub async fn send_item(&self, typed: &str, key: &str, body: &SendToAgentDto) -> Result<Fetched<ItemDto>, CliError> {
        let sent = self
            .client
            .post(&self.path(&["items", key, "turn"]), body, self.token)
            .await;
        let hint = format!(
            "run the same command again with --accept-heap to add {} to your default heaps and send",
            self.heap
        );
        self.named_if_missing(typed, sent)
            .map_err(|err| self.not_agents(err, hint))
    }

    /// `err` as [`CliError::HeapNotAgents`] for this heap, with `hint`, when it is the server's `heap_not_agents`.
    pub(in crate::commands) fn not_agents(&self, err: CliError, hint: String) -> CliError {
        match err {
            CliError::Client(refused) if matches!(&refused, ClientError::Problem { problem, .. } if problem.code == "heap_not_agents") => {
                CliError::HeapNotAgents {
                    heap: self.heap.to_string(),
                    hint,
                    refused,
                }
            }
            other => other,
        }
    }

    /// `DELETE` of the item with `key`'s `turn`: take it back from the agent that has it. It takes no version. A `404`
    /// is reported like [`get_item`](Self::get_item)'s.
    pub async fn take_back_item(&self, typed: &str, key: &str) -> Result<Fetched<ItemDto>, CliError> {
        let taken = self
            .client
            .delete(&self.path(&["items", key, "turn"]), self.token)
            .await;
        self.named_if_missing(typed, taken)
    }

    /// `answer`, with a `404` reported as the item `typed` not being in the heap.
    fn named_if_missing(
        &self,
        typed: &str,
        answer: Result<Fetched<ItemDto>, ClientError>,
    ) -> Result<Fetched<ItemDto>, CliError> {
        match answer {
            Ok(item) => Ok(item),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(CliError::NoSuchItem {
                name: typed.to_owned(),
                heap: self.heap.to_string(),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `POST` of `body` to the item with `key`'s `to-step`: make the note a step of the task `body` names, and close it
    /// as became. It takes no version. A `404` is reported like [`get_item`](Self::get_item)'s.
    pub async fn to_step_item(
        &self,
        typed: &str,
        key: &str,
        body: &ItemToStepDto,
    ) -> Result<Fetched<ItemDto>, CliError> {
        let made = self
            .client
            .post(&self.path(&["items", key, "to-step"]), body, self.token)
            .await;
        self.named_if_missing(typed, made)
    }

    /// `PATCH` of `body` to the item with `key`, which is at `version`. A stale or closed item's refusal names the
    /// item as `team/heap/key`, so the hint built from it works whatever heap is the default and is safe to paste.
    pub async fn patch_item(
        &self,
        key: &str,
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<ItemDto>, CliError> {
        match self
            .client
            .patch(&self.path(&["items", key]), body, version, self.token)
            .await
        {
            Ok(item) => Ok(item),
            Err(source @ ClientError::Problem { .. }) if is_stale_or_closed(&source) => Err(CliError::ItemRefused {
                name: format!("{}/{key}", self.heap),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }
}

pub(in crate::commands) fn is_stale_or_closed(err: &ClientError) -> bool {
    matches!(err, ClientError::Problem { problem, .. } if matches!(problem.code.as_str(), "version_conflict" | "item_closed"))
}

/// Where an item is: the heap it named itself, or the heap to look up for its key.
pub(in crate::commands) enum HeapSpot<'a> {
    Known(HeapHandle),
    Named(HeapName<'a>),
}

impl HeapSpot<'_> {
    pub async fn resolve(self, client: &ApiClient, token: &Credential) -> Result<HeapHandle, CliError> {
        match self {
            Self::Known(handle) => Ok(handle),
            Self::Named(name) => resolve_heap_handle(name, client, token).await,
        }
    }
}

/// The item a command named, found without asking the server.
pub(in crate::commands) struct ItemLocation<'a> {
    pub key: String,
    pub heap: HeapSpot<'a>,
}

/// Where the item `typed` is. A key is in the current heap; a path or link names its own heap, which beats the
/// environment and the config file, but not a different `--heap`.
pub(in crate::commands) fn locate_item<'a>(
    typed: &str,
    item: ItemName,
    heap_flag: Option<&'a str>,
    app: &'a App,
) -> Result<ItemLocation<'a>, CliError> {
    match item {
        ItemName::Key(key) => Ok(ItemLocation {
            key,
            heap: HeapSpot::Named(named_heap(heap_flag, app)?),
        }),
        ItemName::Full { heap, key } => {
            if let Some(flag) = heap_flag
                && is_other_heap(&heap, HeapName::parse(flag)?)
            {
                return Err(UsageError::ItemInOtherHeap {
                    item: typed.to_owned(),
                    item_heap: heap.to_string(),
                    flag_heap: flag.to_owned(),
                }
                .into());
            }
            Ok(ItemLocation {
                key,
                heap: HeapSpot::Known(heap),
            })
        }
    }
}

/// Whether `named` isn't `heap`. A bare slug is the same heap if the slugs match.
pub(in crate::commands) fn is_other_heap(heap: &HeapHandle, named: HeapName<'_>) -> bool {
    match named {
        HeapName::Full { team, heap: slug } => team != heap.team || slug != heap.heap,
        HeapName::Bare(slug) => slug != heap.heap,
    }
}

/// The due time `raw` stands for: a date is a firm deadline; anything else is a rough choice, looked up in the
/// server's `GET /due-choices`.
pub(super) async fn resolve_due(raw: &str, client: &ApiClient, token: &Credential) -> Result<DueInputDto, CliError> {
    match DueWhen::parse(raw) {
        DueWhen::Date(date) => Ok(due_on(&date)),
        DueWhen::Rough(typed) => {
            let choices = client.get::<DueChoicesDto>(&["due-choices"], NO_QUERY, token).await?;
            Ok(match_due_choice(&typed, &choices.value)?)
        }
    }
}

/// The help for `--due`, naming every rough choice the way it's typed, `next-week`, so an agent reading the guide
/// needn't guess one. The labels are the shared rule's, not a copy, since help is read offline; the dates and the match
/// still come from the server's list.
pub(super) fn describe_due_flag() -> String {
    let choices: Vec<String> = domain::due::list_due_choice_labels()
        .into_iter()
        .map(|label| label.replace(' ', "-"))
        .collect();
    format!("When: a date, YYYY-MM-DD, or a rough choice: {}", choices.join(", "))
}

/// What `add_missing_tags` got done before one failed: the tags added, the names it didn't add (the failed one and the
/// ones after it), and why.
pub(in crate::commands) struct TagsNotAdded {
    pub added: Vec<TagDto>,
    pub left: Vec<String>,
    pub error: CliError,
}

/// Adds each of `names` as a tag of the heap, one at a time in order, and gives the new tags. It says nothing: the
/// command's flow does. When one can't be added the tags added before stay.
pub(in crate::commands) async fn add_missing_tags(
    names: &[String],
    api: &HeapApi<'_>,
) -> Result<Vec<TagDto>, TagsNotAdded> {
    let mut added = Vec::with_capacity(names.len());
    for (done, name) in names.iter().enumerate() {
        let body = CreateTagDto {
            name: name.clone(),
            description: None,
            color: None,
        };
        match api.post::<TagDto>(&["tags"], &body).await {
            Ok(tag) => added.push(tag.value),
            Err(error) => {
                return Err(TagsNotAdded {
                    added,
                    left: names[done..].to_vec(),
                    error,
                });
            }
        }
    }
    Ok(added)
}

/// The note for tags `left` unadded: `failed_what` is what didn't happen to the item.
pub(in crate::commands) fn tags_not_added_note(left: &[String], failed_what: &str) -> String {
    let quoted: Vec<String> = left.iter().map(|name| format!("\"{name}\"")).collect();
    let noun = if quoted.len() == 1 { "tag" } else { "tags" };
    format!("Couldn't add the {noun} {}, so {failed_what}.", quoted.join(", "))
}

/// Refuses a name no tag can have, before anything is written.
pub(in crate::commands) fn check_tag_names(names: &[String]) -> Result<(), UsageError> {
    for name in names {
        TagName::parse(name).map_err(|err| UsageError::BadNewTag {
            name: name.clone(),
            reason: err.to_string(),
        })?;
    }
    Ok(())
}

/// `ids` without repeats, in the order they first appear.
pub(in crate::commands) fn dedupe(ids: Vec<Uuid>) -> Vec<Uuid> {
    let mut seen = Vec::with_capacity(ids.len());
    for id in ids {
        if !seen.contains(&id) {
            seen.push(id);
        }
    }
    seen
}

/// The tag IDs `current` with `added` after them and `removed` taken out. Tags already there keep their order, new
/// ones come in the order given, and none repeats. Shared by the commands that take `--tag` and `--untag`.
pub(in crate::commands) fn merge_tag_ids(
    current: impl IntoIterator<Item = Uuid>,
    added: Vec<Uuid>,
    removed: &[Uuid],
) -> Vec<Uuid> {
    dedupe(
        current
            .into_iter()
            .chain(added)
            .filter(|id| !removed.contains(id))
            .collect(),
    )
}

/// A `--parameter NAME=OPTION` as typed: the parameter and the option, trimmed, each a name or an ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterSetting {
    pub parameter: String,
    pub option: String,
}

/// Reads `NAME=OPTION`, split at the first `=` so an option may hold one. Both sides are trimmed, as the server
/// trims names and labels, and neither may be empty.
pub fn parse_parameter_setting(raw: &str) -> Result<ParameterSetting, String> {
    let bad = || format!("--parameter takes NAME=OPTION, such as --parameter Area=Backend; got `{raw}`");
    let (parameter, option) = raw.split_once('=').ok_or_else(bad)?;
    let (parameter, option) = (parameter.trim(), option.trim());
    if parameter.is_empty() || option.is_empty() {
        return Err(bad());
    }
    Ok(ParameterSetting {
        parameter: parameter.to_owned(),
        option: option.to_owned(),
    })
}

/// The patch map for the `--parameter` and `--no-parameter` flags: each parameter's ID to its new option, or to
/// `None` to clear it. A parameter named twice with different values, or both set and cleared, is a usage error.
pub(super) fn resolve_parameter_values(
    set: &[ParameterSetting],
    clear: &[String],
    parameters: &ParameterListDto,
    heap: &HeapHandle,
) -> Result<BTreeMap<Uuid, Option<Uuid>>, CliError> {
    let mut values = BTreeMap::new();
    for setting in set {
        let parameter = find_parameter(&setting.parameter, parameters, heap)?;
        let option = find_option(&setting.option, parameter, heap)?;
        // The same option given twice is kept once, as a repeated --tag is.
        if values
            .insert(parameter.id, Some(option.id))
            .is_some_and(|before| before != Some(option.id))
        {
            return Err(UsageError::ParameterTwice {
                flag: "--parameter",
                name: parameter.name.clone(),
            }
            .into());
        }
    }
    for typed in clear {
        let parameter = find_parameter(typed.trim(), parameters, heap)?;
        match values.insert(parameter.id, None) {
            None => {}
            Some(Some(_)) => {
                return Err(UsageError::ParameterAndNoParameter {
                    name: parameter.name.clone(),
                }
                .into());
            }
            Some(None) => {
                return Err(UsageError::ParameterTwice {
                    flag: "--no-parameter",
                    name: parameter.name.clone(),
                }
                .into());
            }
        }
    }
    Ok(values)
}

/// The patch map for the parameter flags, from one read of the heap's parameters; `None` without a flag, so
/// nothing is read.
pub(super) async fn parameter_values(
    set: &[ParameterSetting],
    clear: &[String],
    api: &HeapApi<'_>,
) -> Result<Option<BTreeMap<Uuid, Option<Uuid>>>, CliError> {
    if set.is_empty() && clear.is_empty() {
        return Ok(None);
    }
    let parameters = api.get::<ParameterListDto>(&["parameters"], NO_QUERY).await?;
    resolve_parameter_values(set, clear, &parameters.value, api.heap).map(Some)
}

/// Titles longer than this are cut short in a table, so the columns after them stay on screen.
pub(super) const TITLE_WIDTH: usize = 60;

/// `team/heap`, the name every item command takes for a heap.
pub(super) fn heap_label(heap: &ItemHeapDto) -> String {
    format!("{}/{}", heap.team_slug, heap.slug)
}

/// ` · with Ada's agent` when the item is in an agent's hands, to follow its state as in `Open · with Ada's agent`
/// (` · with an agent` when the holder isn't known); empty when it has no open turn. An item with no turn of its own
/// that the note it was split from holds names the note's holder the same way.
pub(super) fn with_holder_text(item: &ItemDto) -> String {
    match (item.agent_state, &item.holder) {
        (AgentStateDto::None, _) => item
            .held_with_note
            .as_ref()
            .map(|held| format!(" · with {}'s agent", held.holder.display_name))
            .unwrap_or_default(),
        (_, Some(holder)) => format!(" · with {}'s agent", holder.display_name),
        (_, None) => " · with an agent".to_owned(),
    }
}

/// Effort and impact as `S/M`, with `-` for one that's unset.
pub(super) fn sizes_text(effort: Option<SizeDto>, impact: Option<SizeDto>) -> String {
    let size = |size: Option<SizeDto>| size.map_or("-", SizeDto::label);
    format!("{}/{}", size(effort), size(impact))
}

pub(super) fn due_cell(item: &ItemDto) -> Cell {
    match &item.due {
        Some(due) if due.overdue => Cell::toned(due.label.clone(), Tone::Alert),
        Some(due) => Cell::new(due.label.clone()),
        None => Cell::default(),
    }
}

pub(super) fn tags_text(item: &ItemDto) -> String {
    item.tags
        .iter()
        .map(|tag| tag.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
pub(super) mod tests {
    use googletest::prelude::*;

    use super::*;

    /// An item whose own turn is `agent_state` with `holder`, and that its note's turn may hold for `held_by`.
    pub(in crate::commands::item) fn held_item(
        agent_state: &str,
        holder: Option<&str>,
        held_by: Option<&str>,
    ) -> googletest::Result<ItemDto> {
        let user = |name: &str| serde_json::json!({ "id": Uuid::new_v4(), "display_name": name });
        Ok(serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "key": "k3x9a", "heap_id": Uuid::new_v4(), "title": "Rotate certs",
            "description": null, "kind": "task", "stage": "defined", "stage_choices": [], "state": "open",
            "blocked_by": null, "need": "expected", "effort": null, "impact": null, "due": null, "tags": [],
            "parameters": [], "created_at": 0, "created_label": "today", "created_by": null, "closed_at": null,
            "closed_label": null, "closed_by": null, "closed_group": null, "steps": [], "step_progress": null,
            "version": 1, "allowed_actions": [], "arrives_at": null,
            "agent_state": agent_state,
            "holder": holder.map(user),
            "held_with_note": held_by.map(|name| serde_json::json!({ "holder": user(name), "opened_label": "14:02" })),
        }))?)
    }

    #[gtest]
    fn the_state_names_whose_agent_has_the_item_or_its_note() -> googletest::Result<()> {
        verify_that!(
            with_holder_text(&held_item("running", Some("Ben"), None)?),
            eq(" · with Ben's agent")
        )?;
        verify_that!(
            with_holder_text(&held_item("none", None, Some("Ada"))?),
            eq(" · with Ada's agent")
        )?;
        verify_that!(with_holder_text(&held_item("none", None, None)?), eq(""))
    }

    #[gtest]
    fn sizes_read_as_their_labels_with_a_dash_for_one_unset() {
        expect_that!(sizes_text(Some(SizeDto::S), Some(SizeDto::Xl)), eq("S/XL"));
        expect_that!(sizes_text(None, Some(SizeDto::L)), eq("-/L"));
        expect_that!(sizes_text(None, None), eq("-/-"));
    }

    #[gtest]
    fn a_heap_flag_is_the_items_heap_when_it_names_it() {
        let heap = HeapHandle {
            team: "ada".to_owned(),
            heap: "personal".to_owned(),
        };

        expect_that!(
            is_other_heap(
                &heap,
                HeapName::Full {
                    team: "ada",
                    heap: "personal"
                }
            ),
            eq(false)
        );
        expect_that!(is_other_heap(&heap, HeapName::Bare("personal")), eq(false));
        expect_that!(
            is_other_heap(
                &heap,
                HeapName::Full {
                    team: "infra",
                    heap: "personal"
                }
            ),
            eq(true)
        );
        expect_that!(is_other_heap(&heap, HeapName::Bare("backlog")), eq(true));
    }

    #[gtest]
    fn a_parameter_setting_splits_at_the_first_equals_and_trims() {
        expect_that!(
            parse_parameter_setting("Area=Backend"),
            ok(eq(&setting("Area", "Backend")))
        );
        expect_that!(
            parse_parameter_setting("Area = Back end"),
            ok(eq(&setting("Area", "Back end")))
        );
        expect_that!(
            parse_parameter_setting("Area=Front=End"),
            ok(eq(&setting("Area", "Front=End")))
        );
    }

    #[gtest]
    fn a_parameter_setting_needs_both_sides() {
        for raw in ["Area", "=X", "Area=", " = ", ""] {
            expect_that!(
                parse_parameter_setting(raw),
                err(eq(&format!(
                    "--parameter takes NAME=OPTION, such as --parameter Area=Backend; got `{raw}`"
                )))
            );
        }
    }

    fn parameters() -> googletest::Result<ParameterListDto> {
        let option = |id: u128, label: &str| serde_json::json!({ "id": Uuid::from_u128(id), "label": label });
        Ok(serde_json::from_value(serde_json::json!({
            "heap": { "id": Uuid::new_v4(), "team_id": Uuid::new_v4(), "slug": "personal", "name": "Personal", "archived": false },
            "parameters": [{
                "id": Uuid::from_u128(1), "heap_id": Uuid::new_v4(), "name": "Area", "weight": 10,
                "options": [option(11, "Backend"), option(12, "Frontend")], "archived_options": [],
                "tag_ids": [], "archived_at": null, "version": 1, "allowed_actions": [],
            }, {
                "id": Uuid::from_u128(2), "heap_id": Uuid::new_v4(), "name": "Customer", "weight": 10,
                "options": [option(21, "Acme")], "archived_options": [],
                "tag_ids": [], "archived_at": null, "version": 1, "allowed_actions": [],
            }],
            "archived": [], "allowed_actions": [],
        }))?)
    }

    fn personal() -> HeapHandle {
        HeapHandle {
            team: "ada".to_owned(),
            heap: "personal".to_owned(),
        }
    }

    fn setting(parameter: &str, option: &str) -> ParameterSetting {
        ParameterSetting {
            parameter: parameter.to_owned(),
            option: option.to_owned(),
        }
    }

    #[gtest]
    fn parameter_flags_become_a_map_of_options_and_cleared_values() -> googletest::Result<()> {
        let values = resolve_parameter_values(
            &[setting("area", "frontend")],
            &["Customer".to_owned()],
            &parameters()?,
            &personal(),
        )?;

        verify_that!(
            values,
            unordered_elements_are![
                (eq(&Uuid::from_u128(1)), some(eq(&Uuid::from_u128(12)))),
                (eq(&Uuid::from_u128(2)), none())
            ]
        )
    }

    #[gtest]
    fn a_parameter_named_twice_is_a_usage_error() -> googletest::Result<()> {
        let parameters = parameters()?;
        let same_twice = resolve_parameter_values(
            &[setting("Area", "Backend"), setting("area", "backend")],
            &[],
            &parameters,
            &personal(),
        );
        let twice = resolve_parameter_values(
            &[
                setting("Area", "Backend"),
                setting(&Uuid::from_u128(1).to_string(), "Frontend"),
            ],
            &[],
            &parameters,
            &personal(),
        );
        let both = resolve_parameter_values(
            &[setting("Area", "Backend")],
            &["area".to_owned()],
            &parameters,
            &personal(),
        );

        expect_that!(same_twice.map(|values| values.len()), ok(eq(&1)));
        expect_that!(
            twice.map_err(|e| e.to_string()),
            err(eq("--parameter names Area twice; give it once"))
        );
        expect_that!(
            both.map_err(|e| e.to_string()),
            err(eq("--parameter and --no-parameter both name Area; give it once"))
        );
        Ok(())
    }

    #[gtest]
    fn repeated_ids_are_kept_once_in_first_seen_order() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));

        expect_that!(dedupe(vec![b, a, b, a]), elements_are![eq(&b), eq(&a)]);
    }
}
