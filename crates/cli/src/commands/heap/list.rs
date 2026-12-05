//! `upheap heap list`: every heap the caller can use, by team, from `GET /me`.

use api_types::me::{HeapOverviewDto, MeDto};
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::lookup::{HeapHandle, HeapName, resolve_heap, root_heap};
use crate::output::{Cell, Mode, Output, Tone};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ListArgs {
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Lists each team with its heaps as a tree, marking the team's root heap and archived heaps, and the default one with
/// `*`. `--quiet` prints the heaps' `team/heap` handles one per line.
pub async fn run(args: ListArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let me = client.get::<MeDto>(&["me"], NO_QUERY, &token).await?;
    let teams = &me.value.teams;
    match out.mode() {
        Mode::Json => out.json(&me.body)?,
        Mode::Quiet => {
            for team in teams {
                for heap in &team.heaps {
                    out.line(&format!("{}/{}", team.slug, heap.heap.slug))?;
                }
            }
        }
        Mode::Human => {
            // A default that names no heap of the caller's marks nothing; commands that use it say why.
            let default = app
                .heap_name(None)
                .and_then(|name| HeapName::parse(name).ok())
                .and_then(|name| resolve_heap(name, &me.value).ok());
            render(&me.value, default.as_ref(), out)?;
        }
    }
    Ok(())
}

fn render(me: &MeDto, default: Option<&HeapHandle>, out: &mut Output) -> std::io::Result<()> {
    for (index, team) in me.teams.iter().enumerate() {
        if index > 0 {
            out.line("")?;
        }
        let personal = if team.personal { ", personal" } else { "" };
        let heading = format!("{} ({}{personal})", team.name, team.slug);
        out.line_toned(&heading, Tone::Strong)?;
        if team.heaps.is_empty() {
            out.line_toned("  no heaps", Tone::Dim)?;
            continue;
        }
        let is_default = |slug: &str| default.is_some_and(|d| d.team == team.slug && d.heap == slug);
        let root = root_heap(&team.heaps).map(|root| root.heap.id);
        let ordered = tree_order(&team.heaps);
        let rows: Vec<Vec<Cell>> = ordered
            .iter()
            .map(|&(depth, heap)| {
                let tone = if is_default(&heap.heap.slug) {
                    Tone::Strong
                } else {
                    Tone::Plain
                };
                vec![
                    Cell::toned(format!("{}{}/{}", "  ".repeat(depth), team.slug, heap.heap.slug), tone),
                    Cell::new(heap.heap.name.clone()),
                    Cell::toned(format!("{} open", heap.open_count), Tone::Dim),
                    Cell::toned(
                        if root == Some(heap.heap.id) {
                            "root"
                        } else if heap.heap.archived {
                            "archived"
                        } else {
                            ""
                        },
                        Tone::Dim,
                    ),
                ]
            })
            .collect();
        for (&(_, heap), line) in ordered.iter().zip(out.render_table(&rows)) {
            let mark = if is_default(&heap.heap.slug) { "* " } else { "  " };
            out.table_line(mark, &line)?;
        }
    }
    Ok(())
}

/// The heaps in tree order with each one's depth: the top-level ones, which are those whose parent isn't among
/// `heaps`, each followed by the heaps under it, in the order given among siblings.
fn tree_order(heaps: &[HeapOverviewDto]) -> Vec<(usize, &HeapOverviewDto)> {
    fn push<'a>(
        heaps: &'a [HeapOverviewDto],
        heap: &'a HeapOverviewDto,
        depth: usize,
        ordered: &mut Vec<(usize, &'a HeapOverviewDto)>,
    ) {
        ordered.push((depth, heap));
        for child in heaps.iter().filter(|child| child.parent_id == Some(heap.heap.id)) {
            push(heaps, child, depth + 1, ordered);
        }
    }
    let mut ordered = Vec::with_capacity(heaps.len());
    let roots = heaps.iter().filter(|heap| {
        heap.parent_id
            .is_none_or(|parent| heaps.iter().all(|other| other.heap.id != parent))
    });
    for root in roots {
        push(heaps, root, 0, &mut ordered);
    }
    ordered
}
