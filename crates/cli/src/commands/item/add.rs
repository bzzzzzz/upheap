//! `upheap item add <title>`: add an item to a heap, and say where it landed, or when a reminder joins the list.

use api_types::common::{ItemDto, KindDto, NeedDto, SizeDto};
use api_types::heaps::HeapDto;
use api_types::items::{AgeDto, CreateItemDto, ItemPatchDto, OriginInputDto, RankedListDto, RankedQuery};
use api_types::steps::{AddStepDto, NewStepDto};
use api_types::tags::TagListDto;
use api_types::turns::{NotSentDto, ReachDto, SendToAgentDto};
use clap::Args;
use domain::item::Title;
use domain::step::MAX_STEPS;
use uuid::Uuid;

use super::common::{
    ParameterSetting, add_missing_tags, check_tag_names, dedupe, describe_due_flag, parameter_values,
    parse_parameter_setting, resolve_due, tags_not_added_note,
};
use super::show::{held_text, turn_text};
use crate::client::ApiClient;
use crate::client::Credential;
use crate::client::NO_QUERY;
use crate::commands::heap_api::{
    HeapApi, named_heap, read_context, read_description, read_text_flag, resolve_heap_handle,
};
use crate::commands::{HeapArgs, SharedArgs, UsageError, parse_api_value};
use crate::lookup::{HeapHandle, ItemName, LookupError, resolve_tags, resolve_tags_or_missing};
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct AddArgs {
    /// What needs doing, 1 to 300 characters
    #[arg(value_name = "TITLE")]
    pub title: String,
    /// How much it's needed: idea, nice_to_have, expected, critical. nice_to_have when left out
    #[arg(long, value_name = "NEED", value_parser = parse_api_value::<NeedDto>)]
    pub need: Option<NeedDto>,
    /// More about it, up to 20,000 characters. `-` reads all of stdin. For longer text, use --context-file
    #[arg(long, value_name = "TEXT")]
    pub description: Option<String>,
    /// The item's context, read from this file, or from stdin for `-`. Up to 20,000 characters
    #[arg(long, value_name = "FILE", conflicts_with = "description")]
    pub context_file: Option<String>,
    /// How much work: s, m, l, xl
    #[arg(long, value_name = "SIZE", value_parser = parse_api_value::<SizeDto>)]
    pub effort: Option<SizeDto>,
    /// How much it matters: s, m, l, xl
    #[arg(long, value_name = "SIZE", value_parser = parse_api_value::<SizeDto>)]
    pub impact: Option<SizeDto>,
    #[arg(long, value_name = "WHEN", help = describe_due_flag())]
    pub due: Option<String>,
    /// A tag of the heap, by name or ID. Repeat for more
    #[arg(long, value_name = "NAME")]
    pub tag: Vec<String>,
    /// Add each --tag the heap doesn't have as a new tag of the heap, instead of refusing it
    #[arg(long, requires = "tag")]
    pub create_tags: bool,
    /// Set a parameter of the heap to one of its options, as NAME=OPTION, each by name or ID. Repeat for more
    #[arg(long, value_name = "NAME=OPTION", value_parser = parse_parameter_setting)]
    pub parameter: Vec<ParameterSetting>,
    /// Add it as a task, not a note
    #[arg(long, conflicts_with = "reminder")]
    pub task: bool,
    /// A step of the task, 1 to 300 characters, in order. Repeat for more; needs --task
    #[arg(long, value_name = "TITLE", requires = "task", value_parser = parse_step_title)]
    pub step: Vec<String>,
    /// Add it as a reminder for this date: out of the list until then. A date, YYYY-MM-DD, or a rough choice such
    /// as next-week
    #[arg(long, value_name = "WHEN", conflicts_with_all = ["due", "task"])]
    pub reminder: Option<String>,
    /// Make it from this note, to split the note into several items: its key, team/heap/key or link. It is added in
    /// the note's heap, or with --heap in a heap made from the note, and needs --need and --age
    #[arg(long, value_name = "ITEM", requires_all = ["need", "age"], conflicts_with = "reminder")]
    pub from: Option<String>,
    /// With --from: `keep` ranks it from the note's age, `new` from now
    #[arg(long, value_name = "AGE", requires = "from", value_parser = parse_api_value::<AgeDto>)]
    pub age: Option<AgeDto>,
    /// Start it blocked by this item, named like ITEM. It must be in the same heap and not closed
    #[arg(long, value_name = "ITEM")]
    pub blocked_by: Option<String>,
    /// Send it to an agent as it's added, to its next stable state
    #[arg(long, conflicts_with = "reminder")]
    pub send: bool,
    /// With --send: go on through the stable states until the work is done, not just to the next one
    #[arg(long, requires = "send")]
    pub all_the_way: bool,
    /// With --send: something to tell the agent, or - to read it from stdin. At most 2,000 characters
    #[arg(long, value_name = "TEXT", requires = "send")]
    pub line: Option<String>,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// A step title as the server takes it, so a bad one is refused before anything is added.
fn parse_step_title(raw: &str) -> Result<String, String> {
    Title::parse(raw).map(|_| raw.to_owned()).map_err(|err| err.to_string())
}

/// Adds the item with its steps in the one request, so they are written with it and before any turn it opens. A server
/// that drops them (from before steps on create, which also ignored unknown fields) returns the item without them, and
/// then they are added one by one, in order. Every server that refuses unknown fields takes steps. Human output says
/// where it landed, from one read of the list after the add; `--quiet` prints the new item's key and `--json` the
/// created item, with its steps when there are any. A failed step add stops there, so the item keeps the steps sent so
/// far.
pub async fn run(args: AddArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    if args.step.len() > MAX_STEPS {
        return Err(UsageError::TooManySteps {
            given: args.step.len(),
            max: MAX_STEPS,
        }
        .into());
    }
    let from_name = args.from.as_deref().map(ItemName::parse).transpose()?;
    let blocker_name = args.blocked_by.as_deref().map(ItemName::parse).transpose()?;
    // The heap the item is added to: the one named, else the note's, else the default.
    let named = match (&from_name, args.heap.name.as_deref()) {
        (Some(ItemName::Full { .. }), None) => None,
        (_, flag) => Some(named_heap(flag, app)?),
    };
    let description = match (&args.description, &args.context_file) {
        (Some(raw), _) => Some(read_description(raw, app).await?),
        (None, Some(path)) => Some(read_context(path, app).await?),
        (None, None) => None,
    };
    let send = match args.send {
        true => Some(SendToAgentDto {
            reach: if args.all_the_way {
                ReachDto::AllTheWay
            } else {
                ReachDto::One
            },
            goal: None,
            line: match &args.line {
                Some(raw) => Some(read_text_flag(raw, "--line", app).await?),
                None => None,
            },
            accept_heap: false,
            changed_at: None,
        }),
        false => None,
    };
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let heap = match (named, &from_name) {
        (Some(name), _) => resolve_heap_handle(name, &client, &token).await?,
        (None, Some(ItemName::Full { heap, .. })) => heap.clone(),
        // `named` is only `None` for a `--from` that names its own heap.
        (None, _) => resolve_heap_handle(named_heap(args.heap.name.as_deref(), app)?, &client, &token).await?,
    };
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    // With --create-tags, the tags the heap doesn't have are added after everything else is read, right before the item.
    let (mut tag_ids, missing_tags) = if args.tag.is_empty() {
        (None, Vec::new())
    } else {
        let tags = api.get::<TagListDto>(&["tags"], NO_QUERY).await?;
        if args.create_tags {
            let (found, missing) = resolve_tags_or_missing(&args.tag, &tags.value, &heap);
            check_tag_names(&missing)?;
            (Some(found), missing)
        } else {
            let found = resolve_tags(&args.tag, &tags.value, &heap).map_err(LookupError::offering_add)?;
            (Some(found), Vec::new())
        }
    };
    let parameter_values = parameter_values(&args.parameter, &[], &api).await?.map(|values| {
        values
            .into_iter()
            .filter_map(|(id, option)| Some((id, option?)))
            .collect()
    });
    // A reminder's date is sent as its due, which the server makes firm.
    let due = match args.reminder.as_ref().or(args.due.as_ref()) {
        Some(raw) => Some(resolve_due(raw, &client, &token).await?),
        None => None,
    };
    let kind = if args.reminder.is_some() {
        Some(KindDto::Reminder)
    } else {
        args.task.then_some(KindDto::Task)
    };
    let origin = match (from_name, args.from.as_deref(), args.age) {
        (Some(name), Some(typed), Some(age)) => Some(OriginInputDto {
            item_id: origin_id_of(name, typed, args.heap.name.is_some(), &api).await?,
            age,
        }),
        _ => None,
    };
    let blocked_by = match (blocker_name, args.blocked_by.as_deref()) {
        (Some(name), Some(typed)) => Some(item_id_of(name, typed, &heap, &client, &token).await?),
        _ => None,
    };
    if let Some(ids) = tag_ids.as_mut() {
        let (added, failure) = match add_missing_tags(&missing_tags, &api).await {
            Ok(added) => (added, None),
            Err(failed) => (failed.added, Some((failed.left, failed.error))),
        };
        if out.mode() != Mode::Json {
            for tag in &added {
                out.note(&format!("Added tag \"{}\".", tag.name))?;
            }
            if let Some((left, _)) = &failure {
                out.note(&tags_not_added_note(left, "the item wasn't added"))?;
            }
        }
        if let Some((_, error)) = failure {
            return Err(error);
        }
        ids.extend(added.iter().map(|tag| tag.id));
        *ids = dedupe(std::mem::take(ids));
    }
    let body = CreateItemDto {
        title: args.title,
        description,
        kind,
        need: args.need.unwrap_or(NeedDto::NiceToHave),
        effort: args.effort,
        impact: args.impact,
        due,
        tag_ids,
        parameter_values,
        origin,
        blocked_by,
        send,
        steps: args
            .step
            .iter()
            .map(|title| NewStepDto {
                title: title.clone(),
                context: None,
            })
            .collect(),
    };
    let mut added = api
        .post::<ItemDto>(&["items"], &body)
        .await
        .map_err(|err| api.not_agents(err, format!("upheap work accept {heap}")))?;
    if needs_task_patch(args.task, &added.value) {
        // A server from before `kind` on create ignored it and added a note.
        let patch = ItemPatchDto {
            kind: Some(KindDto::Task),
            ..ItemPatchDto::default()
        };
        let key = added.value.key.clone();
        added = match api.patch_item(&key, added.value.version, &patch).await {
            Ok(task) => task,
            Err(err) => {
                // With --json, stderr carries only the problem body, which scripts parse.
                if out.mode() != Mode::Json {
                    out.note(&format!(
                        "{key} was added as a note; make it a task with `upheap item to-task {key}`"
                    ))?;
                }
                return Err(err);
            }
        };
    }
    let steps = args.step.len();
    let to_post = if needs_step_posts(&args.step, &added.value) {
        args.step.as_slice()
    } else {
        &[]
    };
    for (sent, title) in to_post.iter().enumerate() {
        let body = AddStepDto {
            title: title.clone(),
            context: None,
            after: None,
        };
        added = match api.post_step(&added.value.key, &added.value.key, &body).await {
            Ok(item) => item,
            Err(err) => {
                // With --json, stderr carries only the problem body, which scripts parse; stdout gets the item as it
                // stands, so a script still learns it was added and with which steps.
                if out.mode() == Mode::Json {
                    out.json(&added.body)?;
                } else {
                    out.note(&partial_steps_note(&added.value.key, sent, steps))?;
                }
                return Err(err);
            }
        };
    }
    if args.reminder.is_some() && added.value.kind != KindDto::Reminder && out.mode() != Mode::Json {
        // A server from before reminders ignored the kind, and added a note with a due date. A note can't become a
        // reminder, so it stays as added.
        out.note(&format!(
            "warning: {} was added as a note with a due date, because this server doesn't know reminders",
            added.value.key
        ))?;
    }
    match out.mode() {
        Mode::Json => out.json(&added.body)?,
        Mode::Quiet => out.line(&added.value.key)?,
        Mode::Human if is_to_come(&added.value, app.env.now) => out.line(&to_come_line(&added.value))?,
        Mode::Human => {
            // The item is added whether or not we can say where it went.
            let landed = api.get::<RankedListDto>(&["items"], &RankedQuery::default()).await;
            let landing = landed
                .as_ref()
                .ok()
                .and_then(|list| find_landing(&list.value, added.value.id));
            let mut line = added_line(&added.value, steps, landing.as_ref());
            if let Some(turn) = &added.value.turn {
                line = format!("{line} {}{}", turn_text(turn), held_text(&added.value));
            }
            out.line(&line)?;
            if let Err(err) = landed {
                out.note(&format!("warning: couldn't read where it landed: {err}"))?;
            }
        }
    }
    if added.value.not_sent == Some(NotSentDto::HeapNotAgents) && out.mode() != Mode::Json {
        out.note(&format!(
            "warning: not sent to an agent: your agent doesn't take work from {heap}"
        ))?;
    }
    Ok(())
}

/// The ID of the item `typed` names (`name` is it, parsed): a key is in `heap`, the heap the new item goes to; a path
/// or link names its own heap.
pub(in crate::commands) async fn item_id_of(
    name: ItemName,
    typed: &str,
    heap: &HeapHandle,
    client: &ApiClient,
    token: &Credential,
) -> Result<Uuid, CliError> {
    let (key, at) = match name {
        ItemName::Key(key) => (key, heap.clone()),
        ItemName::Full { heap, key } => (key, heap),
    };
    let api = HeapApi {
        client,
        token,
        heap: &at,
    };
    Ok(api.get_item(typed, &key).await?.value.id)
}

/// The ID of the note `--from` names. A bare key is the note of the heap the item goes to, or, with `--heap` naming a
/// heap made from a note (`heap_named`), that note, which is in another heap.
async fn origin_id_of(name: ItemName, typed: &str, heap_named: bool, api: &HeapApi<'_>) -> Result<Uuid, CliError> {
    if let (ItemName::Key(key), true) = (&name, heap_named) {
        let target = api.get::<HeapDto>(&[], NO_QUERY).await?;
        if let Some(origin) = target.value.origin.filter(|origin| origin.key == *key) {
            return Ok(origin.id);
        }
    }
    item_id_of(name, typed, api.heap, api.client, api.token).await
}

/// Whether the server added a note although `--task` asked for a task, which only a server older than `kind` on
/// create does.
fn needs_task_patch(task: bool, added: &ItemDto) -> bool {
    task && added.kind != KindDto::Task
}

/// Whether the steps asked for still have to be added one by one: the item came back without them, which only a server
/// older than steps on create does.
fn needs_step_posts(steps: &[String], added: &ItemDto) -> bool {
    !steps.is_empty() && added.steps.as_ref().is_none_or(Vec::is_empty)
}

/// Whether `item` is a reminder whose date hasn't come at `now`: it is out of the list.
pub(super) fn is_to_come(item: &ItemDto, now: jiff::Timestamp) -> bool {
    item.kind == KindDto::Reminder
        && item
            .arrives_at
            .is_some_and(|arrives_at| arrives_at > now.as_millisecond())
}

/// What a reminder that isn't in the list yet says when it is added.
fn to_come_line(item: &ItemDto) -> String {
    let date = item.due.as_ref().map_or("its date", |due| due.date.as_str());
    format!(
        "Added reminder \"{}\" ({}); it joins the list on {date}.",
        item.title, item.key
    )
}

/// What stderr says when step number `sent + 1` of `total` couldn't be added, after `sent` were: the item exists, and
/// the command that adds the rest.
fn partial_steps_note(key: &str, sent: usize, total: usize) -> String {
    let added = if sent == 0 {
        format!("none of its {total} steps")
    } else {
        format!("its first {sent} of {total} steps")
    };
    let rest = if sent == 0 { "them" } else { "the rest" };
    format!("{key} was added with {added}; add {rest} with `upheap step add {key} \"<title>\"`")
}

/// Where an item sits in the list: its place in a group of `of` items.
#[derive(Debug, PartialEq, Eq)]
struct Landing {
    position: u32,
    of: usize,
    group: Group,
}

#[derive(Debug, PartialEq, Eq)]
enum Group {
    Pinned,
    Ranked,
    Blocked,
}

/// Where the item `id` is in the list, if the view shows it.
fn find_landing(list: &RankedListDto, id: Uuid) -> Option<Landing> {
    [
        (Group::Pinned, &list.pinned),
        (Group::Ranked, &list.ranked),
        (Group::Blocked, &list.blocked),
    ]
    .into_iter()
    .find_map(|(group, entries)| {
        entries.iter().find(|entry| entry.item.id == id).map(|entry| Landing {
            position: entry.position,
            of: entries.len(),
            group,
        })
    })
}

fn added_line(item: &ItemDto, steps: usize, landing: Option<&Landing>) -> String {
    let what = match item.kind {
        KindDto::Task => "task ",
        KindDto::Reminder => "reminder ",
        KindDto::Note | KindDto::Unknown => "",
    };
    let with = match steps {
        0 => String::new(),
        1 => " with 1 step".to_owned(),
        n => format!(" with {n} steps"),
    };
    let head = format!("Added {what}\"{}\" ({}){with}", item.title, item.key);
    let Some(landing) = landing else {
        return format!("{head}.");
    };
    let suffix = match landing.group {
        Group::Pinned => " pinned",
        Group::Ranked => "",
        Group::Blocked => " blocked",
    };
    format!("{head}, now {} of {}{suffix}.", ordinal(landing.position), landing.of)
}

/// `n` as an English ordinal: 1st, 2nd, 3rd, 4th, 11th, 21st, 112th.
fn ordinal(n: u32) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    fn sample_item(kind: &str) -> googletest::Result<ItemDto> {
        Ok(serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "key": "k3x9a", "heap_id": Uuid::new_v4(), "title": "Rotate certs",
            "description": null, "kind": kind, "stage": "as_written", "stage_choices": [], "state": "open", "blocked_by": null, "need": "expected",
            "effort": null, "impact": null, "due": null, "tags": [], "parameters": [], "created_at": 0,
            "created_label": "today", "created_by": null, "closed_at": null, "closed_label": null,
            "closed_by": null, "closed_group": null, "steps": [], "step_progress": null, "version": 1, "allowed_actions": [],
            "arrives_at": null,
        }))?)
    }

    #[gtest]
    fn a_reminder_is_to_come_until_its_arrival() -> googletest::Result<()> {
        let mut item = sample_item("reminder")?;
        item.arrives_at = Some(2_000);
        item.due = serde_json::from_value(serde_json::json!({
            "at": 3_000, "date": "2027-03-12", "firm": true, "label": "12 Mar", "overdue": false,
        }))?;

        expect_that!(is_to_come(&item, jiff::Timestamp::from_millisecond(1_000)?), eq(true));
        expect_that!(is_to_come(&item, jiff::Timestamp::from_millisecond(2_000)?), eq(false));
        expect_that!(
            to_come_line(&item),
            eq("Added reminder \"Rotate certs\" (k3x9a); it joins the list on 2027-03-12.")
        );
        expect_that!(
            added_line(&item, 0, None),
            eq("Added reminder \"Rotate certs\" (k3x9a).")
        );
        Ok(())
    }

    #[gtest]
    fn the_line_says_where_the_item_landed_and_in_which_group() -> googletest::Result<()> {
        let item = sample_item("note")?;
        let at = |position, of, group| Landing { position, of, group };

        expect_that!(
            added_line(&item, 0, Some(&at(4, 31, Group::Ranked))),
            eq("Added \"Rotate certs\" (k3x9a), now 4th of 31.")
        );
        expect_that!(
            added_line(&item, 0, Some(&at(1, 2, Group::Pinned))),
            eq("Added \"Rotate certs\" (k3x9a), now 1st of 2 pinned.")
        );
        expect_that!(
            added_line(&item, 0, Some(&at(2, 2, Group::Blocked))),
            eq("Added \"Rotate certs\" (k3x9a), now 2nd of 2 blocked.")
        );
        expect_that!(added_line(&item, 0, None), eq("Added \"Rotate certs\" (k3x9a)."));
        Ok(())
    }

    #[gtest]
    fn the_line_says_task_for_a_task() -> googletest::Result<()> {
        let item = sample_item("task")?;

        expect_that!(
            added_line(
                &item,
                0,
                Some(&Landing {
                    position: 4,
                    of: 31,
                    group: Group::Ranked
                })
            ),
            eq("Added task \"Rotate certs\" (k3x9a), now 4th of 31.")
        );
        Ok(())
    }

    #[gtest]
    fn the_line_counts_the_steps_after_the_key() -> googletest::Result<()> {
        let item = sample_item("task")?;
        let landing = Landing {
            position: 4,
            of: 31,
            group: Group::Ranked,
        };

        expect_that!(
            added_line(&item, 2, Some(&landing)),
            eq("Added task \"Rotate certs\" (k3x9a) with 2 steps, now 4th of 31.")
        );
        expect_that!(
            added_line(&item, 1, None),
            eq("Added task \"Rotate certs\" (k3x9a) with 1 step.")
        );
        Ok(())
    }

    #[gtest]
    fn a_failed_step_names_the_item_and_the_command_for_the_rest() {
        expect_that!(
            partial_steps_note("k3x9a", 2, 5),
            eq("k3x9a was added with its first 2 of 5 steps; add the rest with `upheap step add k3x9a \"<title>\"`")
        );
        expect_that!(
            partial_steps_note("k3x9a", 0, 5),
            eq("k3x9a was added with none of its 5 steps; add them with `upheap step add k3x9a \"<title>\"`")
        );
    }

    #[gtest]
    fn a_step_title_follows_the_servers_rule() {
        expect_that!(parse_step_title("Renew"), ok(eq("Renew")));
        expect_that!(parse_step_title("  "), err(anything()));
        expect_that!(parse_step_title(&"x".repeat(301)), err(anything()));
        expect_that!(parse_step_title(&"x".repeat(300)), ok(anything()));
    }

    #[gtest]
    fn a_note_is_patched_only_when_a_task_was_asked_for() -> googletest::Result<()> {
        let note = sample_item("note")?;
        let task = sample_item("task")?;

        expect_that!(needs_task_patch(true, &note), eq(true));
        expect_that!(needs_task_patch(true, &task), eq(false));
        expect_that!(needs_task_patch(false, &note), eq(false));
        Ok(())
    }

    #[gtest]
    fn steps_are_posted_only_when_the_item_came_back_without_them() -> googletest::Result<()> {
        let bare = sample_item("task")?;
        let mut with_step = sample_item("task")?;
        with_step.steps = serde_json::from_value(serde_json::json!([{
            "id": Uuid::new_v4(), "number": 1, "title": "Renew", "context": null, "state": "open", "version": 1,
            "origin": null, "allowed_actions": [],
        }]))?;
        let asked = vec!["Renew".to_owned()];

        expect_that!(needs_step_posts(&asked, &bare), eq(true));
        expect_that!(needs_step_posts(&asked, &with_step), eq(false));
        expect_that!(needs_step_posts(&[], &bare), eq(false));
        Ok(())
    }

    #[gtest]
    fn ordinals_follow_english() {
        let words: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 101, 111, 112]
            .into_iter()
            .map(ordinal)
            .collect();

        expect_that!(
            words,
            elements_are![
                eq("1st"),
                eq("2nd"),
                eq("3rd"),
                eq("4th"),
                eq("11th"),
                eq("12th"),
                eq("13th"),
                eq("21st"),
                eq("22nd"),
                eq("23rd"),
                eq("101st"),
                eq("111th"),
                eq("112th")
            ]
        );
    }
}
