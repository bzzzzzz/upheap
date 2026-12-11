//! `upheap heap show [<heap>]`: a heap's name, where it sits in its team's tree, your priority for it, its ranking
//! weights, its links and its context.

use api_types::heaps::{HeapActionDto, HeapDto, HeapWeightsDto};
use api_types::me::MeDto;
use api_types::parameters::{ParameterDto, ParameterListDto};
use api_types::tags::TagListDto;
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::commands::heap_api::{HeapApi, indented_context, named_heap};
use crate::lookup::{resolve_heap, root_heap, team_heaps};
use crate::output::{Cell, Mode, Output, Tone};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ShowArgs {
    /// team/heap, or a heap slug only one of your teams has. Without it, the default heap
    #[arg(value_name = "HEAP")]
    pub heap: Option<String>,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Prints the heap's name, its team, its ranking weights, its links and its context. The parameters' weights cost a request,
/// made only for human output. `--json` prints the heap as the API returns it, and `--quiet` nothing.
pub async fn run(args: ShowArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = named_heap(args.heap.as_deref(), app)?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let me = client.get::<MeDto>(&["me"], NO_QUERY, &token).await?;
    let handle = resolve_heap(name, &me.value)?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let heap = api.get::<HeapDto>(&[], NO_QUERY).await?;
    match out.mode() {
        Mode::Json => out.json(&heap.body)?,
        Mode::Quiet => {}
        Mode::Human => {
            let team = me
                .value
                .teams
                .iter()
                .find(|team| team.slug == handle.team)
                .map_or(handle.team.as_str(), |team| team.name.as_str());
            let parameters = api.get::<ParameterListDto>(&["parameters"], NO_QUERY).await?;
            let tag_order = tag_order_names(&heap.value, &api).await?;
            let tree = tree_lines(&heap.value, &handle.team, &me.value);
            render(
                &heap.value,
                &tree,
                &tag_order,
                &parameters.value.parameters,
                team,
                &handle.to_string(),
                out,
            )?;
        }
    }
    Ok(())
}

/// The names of the heap's ranked tags, the highest first. The tags cost a request, made only when the heap has an
/// order.
pub(super) async fn tag_order_names(heap: &HeapDto, api: &HeapApi<'_>) -> Result<Vec<String>, CliError> {
    if heap.tag_order.is_empty() {
        return Ok(Vec::new());
    }
    let tags = api.get::<TagListDto>(&["tags"], NO_QUERY).await?;
    Ok(heap
        .tag_order
        .iter()
        .map(|id| {
            tags.value
                .tags
                .iter()
                .find(|tag| tag.id == *id)
                .map_or_else(|| id.to_string(), |tag| tag.name.clone())
        })
        .collect())
}

/// The lines that place the heap in its team's tree: that it is the team's root heap, or `Under:` its parent, and
/// `Heaps under it:` its children, archived ones marked. Each is left out when there is nothing to say.
fn tree_lines(heap: &HeapDto, team: &str, me: &MeDto) -> Vec<String> {
    let heaps = team_heaps(me, team);
    let mut lines = Vec::new();
    if root_heap(heaps).is_some_and(|root| root.heap.id == heap.id) {
        lines.push("The team's root heap: every other heap of the team sits under it.".to_owned());
    }
    let parent = heaps.iter().find(|other| Some(other.heap.id) == heap.parent_id);
    if let Some(parent) = parent {
        lines.push(format!("Under: {team}/{} ({})", parent.heap.slug, parent.heap.name));
    }
    let children: Vec<String> = heaps
        .iter()
        .filter(|other| other.parent_id == Some(heap.id))
        .map(|child| {
            let archived = if child.heap.archived { " (archived)" } else { "" };
            format!("{team}/{}{archived}", child.heap.slug)
        })
        .collect();
    if !children.is_empty() {
        lines.push(format!("Heaps under it: {}", children.join(", ")));
    }
    lines
}

fn render(
    heap: &HeapDto,
    tree: &[String],
    tag_order: &[String],
    parameters: &[ParameterDto],
    team: &str,
    handle: &str,
    out: &mut Output,
) -> std::io::Result<()> {
    let archived = if heap.archived_at.is_some() { " · archived" } else { "" };
    let prepare = if heap.agents_prepare { "on" } else { "off" };
    out.line_toned(
        &format!(
            "{} · {team}{archived} · agents prepare new notes: {prepare} · your priority: {}",
            heap.name, heap.priority
        ),
        Tone::Strong,
    )?;
    for line in tree {
        out.line(line)?;
    }
    out.line("")?;
    render_weights(&heap.weights, tag_order, parameters, out)?;
    out.line("")?;
    out.line_toned("Links", Tone::Strong)?;
    if heap.links.is_empty() {
        let hint = if heap.allowed_actions.contains(&HeapActionDto::EditLinks) {
            format!("  None. Add one with: upheap heap edit {handle} --link \"<name>=<url>\"")
        } else if heap.archived_at.is_none() {
            "  None. An admin of the team can add one.".to_owned()
        } else {
            "  None.".to_owned()
        };
        out.line_toned(&hint, Tone::Dim)?;
    } else {
        let rows: Vec<Vec<Cell>> = heap
            .links
            .iter()
            .map(|link| vec![Cell::new(link.name.clone()), Cell::new(link.url.clone())])
            .collect();
        for line in out.render_table(&rows) {
            out.table_line("  ", &line)?;
        }
    }
    if let Some(link) = &heap.jira_link {
        out.line("")?;
        out.line(&format!("Jira epic: {} {}", link.epic_key, link.url))?;
        if let Some(error) = &link.last_error {
            out.line_toned(&format!("  last error: {error}"), Tone::Dim)?;
        }
    }
    out.line("")?;
    out.line_toned("Context", Tone::Strong)?;
    match heap.context.as_deref().filter(|text| !text.is_empty()) {
        Some(context) => {
            for line in indented_context(context) {
                out.line(&line)?;
            }
        }
        None if heap.allowed_actions.contains(&HeapActionDto::EditContext) => out.line_toned(
            &format!("  None. Write one with: upheap heap edit {handle} --context-file <file>"),
            Tone::Dim,
        )?,
        // On an active heap only an admin is offered the context; on an archived one nobody writes it.
        None if heap.archived_at.is_none() => {
            out.line_toned("  None. An admin of the team can write one.", Tone::Dim)?;
        }
        None => out.line_toned("  None.", Tone::Dim)?,
    }
    Ok(())
}

/// The Weights section: the heap's five weights, then each of `parameters` (those in use) in the order given, with
/// the word `parameter` dim after it, then the names of the ranked tags in `tag_order` when there are any. Doesn't
/// end with a blank line.
pub(super) fn render_weights(
    weights: &HeapWeightsDto,
    tag_order: &[String],
    parameters: &[ParameterDto],
    out: &mut Output,
) -> std::io::Result<()> {
    let mut rows: Vec<Vec<Cell>> = [
        ("Need", weights.need),
        ("Age", weights.age),
        ("Deadline", weights.deadline),
        ("Value", weights.value),
        ("Tags", weights.tags),
    ]
    .into_iter()
    .map(|(name, weight)| vec![Cell::new(name), Cell::new(weight_text(weight))])
    .collect();
    rows.extend(parameters.iter().map(|parameter| {
        vec![
            Cell::new(parameter.name.clone()),
            Cell::new(weight_text(parameter.weight)),
            Cell::toned("parameter", Tone::Dim),
        ]
    }));
    out.line_toned("Weights", Tone::Strong)?;
    for line in out.render_table(&rows) {
        out.table_line("  ", &line)?;
    }
    if !tag_order.is_empty() {
        out.line(&format!("  Tag order: {}", tag_order.join(", ")))?;
    }
    Ok(())
}

/// A weight as printed: its number, and `(off)` after a zero, which turns the factor off.
fn weight_text(weight: u16) -> String {
    if weight == 0 {
        "0 (off)".to_owned()
    } else {
        weight.to_string()
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn a_zero_weight_reads_off_and_any_other_is_its_number() {
        expect_that!(weight_text(0), eq("0 (off)"));
        expect_that!(weight_text(1), eq("1"));
        expect_that!(weight_text(100), eq("100"));
    }
}
