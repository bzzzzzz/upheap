//! `upheap heap edit [<heap>]`: write or clear a heap's context, add, change or remove its links, or put it under
//! another heap.

use api_types::heaps::{HeapDto, HeapLinkDto, HeapPatchDto};
use api_types::me::MeDto;
use clap::{ArgGroup, Args};

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::commands::heap_api::{HeapApi, ensure_same_team, named_heap, read_context, resolve_parent};
use crate::lookup::{HeapHandle, LookupError, find_heap, root_heap, team_heaps};
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
#[command(group(ArgGroup::new("change").args(["context_file", "no_context"])))]
pub struct EditArgs {
    /// team/heap, or a heap slug only one of your teams has. Without it, the default heap
    #[arg(value_name = "HEAP")]
    pub heap: Option<String>,
    /// The heap's context, read from this file, or from stdin for `-`, up to 20,000 characters.
    /// Only an admin of the team may change it
    #[arg(long, value_name = "FILE")]
    pub context_file: Option<String>,
    /// Clear the heap's context. Only an admin of the team may
    #[arg(long)]
    pub no_context: bool,
    /// Add a named link, or change the address of the one with that name: NAME=URL (repeatable). Only an admin of the
    /// team may change the links
    #[arg(long, value_name = "NAME=URL", value_parser = parse_link)]
    pub link: Vec<(String, String)>,
    /// Remove the link with this name (repeatable). Only an admin of the team may
    #[arg(long, value_name = "NAME")]
    pub unlink: Vec<String>,
    /// Remove all the heap's links. Only an admin of the team may
    #[arg(long, conflicts_with_all = ["link", "unlink"])]
    pub no_links: bool,
    /// Put the heap under this heap of the same team: team/heap or its slug
    #[arg(long, value_name = "HEAP", conflicts_with = "no_parent")]
    pub parent: Option<String>,
    /// Gone, since every heap sits under its team's root heap: kept hidden to refuse it with the --parent that puts the
    /// heap under the root
    #[arg(long, hide = true)]
    pub no_parent: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Reads `NAME=URL`, split at the first `=` so the address may hold one. The name is trimmed and may not be empty; the
/// server checks the address.
fn parse_link(raw: &str) -> Result<(String, String), String> {
    let bad = || format!("--link takes NAME=URL, such as --link Repo=https://example.com/repo; got `{raw}`");
    let (name, url) = raw.split_once('=').ok_or_else(bad)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(bad());
    }
    Ok((name.to_owned(), url.to_owned()))
}

/// The heap's links after the changes: those of `unlink` removed first, then each of `link` given its address where
/// the heap has a link of that name, or added at the end where it has none. A name in `unlink` the heap doesn't have
/// fails with [`LookupError::UnknownLink`], naming the links it has.
fn apply_link_changes(
    heap: &str,
    current: &[HeapLinkDto],
    unlink: &[String],
    link: &[(String, String)],
) -> Result<Vec<HeapLinkDto>, LookupError> {
    let mut links = current.to_vec();
    for name in unlink {
        let name = name.trim();
        let Some(at) = links.iter().position(|existing| existing.name == name) else {
            return Err(LookupError::UnknownLink {
                name: name.to_owned(),
                heap: heap.to_owned(),
                known: current.iter().map(|existing| existing.name.clone()).collect(),
            });
        };
        links.remove(at);
    }
    for (name, url) in link {
        match links.iter_mut().find(|existing| existing.name == *name) {
            Some(existing) => existing.url.clone_from(url),
            None => links.push(HeapLinkDto {
                name: name.clone(),
                url: url.clone(),
            }),
        }
    }
    Ok(links)
}

/// Sets the context from the file as read (the server trims it, so an empty file clears it), or clears it, changes the
/// heap's links (the current ones with the `--unlink`s removed and then the `--link`s applied, or none with
/// `--no-links`; an `--unlink` of a name the heap doesn't have is refused with exit 3 before any write), and puts the
/// heap under a heap of its team, all in one request. A parent of another team, a parent for the team's root heap and
/// `--no-parent` are refused before any write, with exit 3 like the server's refusals: `GET /me` comes first, so the
/// `--no-parent` hint can name the root. Human output says what changed; `--quiet` prints nothing and `--json` the
/// heap.
pub async fn run(args: EditArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let links_given = !args.link.is_empty() || !args.unlink.is_empty() || args.no_links;
    if args.context_file.is_none() && !args.no_context && !links_given && args.parent.is_none() && !args.no_parent {
        if out.mode() == Mode::Human {
            out.line(
                "Nothing to change: give --context-file, --no-context, --link, --unlink, --no-links or --parent.",
            )?;
        }
        return Ok(());
    }
    let name = named_heap(args.heap.as_deref(), app)?;
    let context = match &args.context_file {
        Some(path) => Some(Some(read_context(path, app).await?)),
        None => args.no_context.then_some(None),
    };
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let me = client.get::<MeDto>(&["me"], NO_QUERY, &token).await?;
    let (handle, overview) = find_heap(name, &me.value)?;
    let root = root_heap(team_heaps(&me.value, &handle.team));
    if args.no_parent {
        let root = root.map_or_else(
            || "the team's root heap".to_owned(),
            |root| {
                HeapHandle {
                    team: handle.team.clone(),
                    heap: root.heap.slug.clone(),
                }
                .to_string()
            },
        );
        return Err(LookupError::NoTopLevel {
            heap: handle.to_string(),
            root,
        }
        .into());
    }
    if args.parent.is_some() && root.is_some_and(|root| root.heap.id == overview.heap.id) {
        return Err(LookupError::RootHasNoParent {
            heap: handle.to_string(),
        }
        .into());
    }
    let parent = match &args.parent {
        Some(typed) => {
            let (parent, id) = resolve_parent(typed, &me.value)?;
            ensure_same_team(&parent, &handle.team)?;
            Some((parent, id))
        }
        None => None,
    };
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let current = api.get::<HeapDto>(&[], NO_QUERY).await?;
    let context_given = context.is_some();
    let links = if args.no_links {
        Some(Vec::new())
    } else if links_given {
        Some(apply_link_changes(
            &handle.to_string(),
            &current.value.links,
            &args.unlink,
            &args.link,
        )?)
    } else {
        None
    };
    let patch = HeapPatchDto {
        context,
        links,
        parent_id: parent.as_ref().map(|(_, id)| Some(*id)),
        ..HeapPatchDto::default()
    };
    let edited = api.patch::<HeapDto>(&[], current.value.version, &patch).await?;
    match out.mode() {
        Mode::Json => out.json(&edited.body)?,
        Mode::Quiet => {}
        Mode::Human if edited.value.version == current.value.version => {
            out.line(&format!("No change to {handle}."))?;
        }
        Mode::Human => {
            if context_given && edited.value.context != current.value.context {
                out.line(&format!("Updated the context of {handle}."))?;
            }
            if edited.value.links != current.value.links {
                out.line(&format!("Updated the links of {handle}."))?;
            }
            if let Some((parent, _)) = &parent
                && edited.value.parent_id != current.value.parent_id
            {
                out.line(&format!("Put {handle} under {parent}."))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    fn link(name: &str, url: &str) -> HeapLinkDto {
        HeapLinkDto {
            name: name.to_owned(),
            url: url.to_owned(),
        }
    }

    fn pair(name: &str, url: &str) -> (String, String) {
        (name.to_owned(), url.to_owned())
    }

    fn current() -> Vec<HeapLinkDto> {
        vec![
            link("Repo", "https://example.com/repo"),
            link("Docs", "https://example.com/docs"),
        ]
    }

    #[gtest]
    fn a_link_with_an_existing_name_gets_the_new_address_in_place() {
        let links = apply_link_changes("t/h", &current(), &[], &[pair("Repo", "https://example.com/new")]);

        expect_that!(
            links,
            ok(elements_are![
                eq(&link("Repo", "https://example.com/new")),
                eq(&link("Docs", "https://example.com/docs"))
            ])
        );
    }

    #[gtest]
    fn a_link_with_a_new_name_is_added_at_the_end() {
        let links = apply_link_changes("t/h", &current(), &[], &[pair("Board", "https://example.com/board")]);

        expect_that!(
            links,
            ok(elements_are![
                eq(&link("Repo", "https://example.com/repo")),
                eq(&link("Docs", "https://example.com/docs")),
                eq(&link("Board", "https://example.com/board"))
            ])
        );
    }

    #[gtest]
    fn unlinks_come_off_before_links_are_applied() {
        let links = apply_link_changes(
            "t/h",
            &current(),
            &["Repo".to_owned()],
            &[pair("Repo", "https://example.com/again")],
        );

        expect_that!(
            links,
            ok(elements_are![
                eq(&link("Docs", "https://example.com/docs")),
                eq(&link("Repo", "https://example.com/again"))
            ])
        );
    }

    #[gtest]
    fn unlinking_an_unknown_name_names_the_links_the_heap_has() {
        let links = apply_link_changes("t/h", &current(), &["Board".to_owned()], &[]);

        expect_that!(
            links,
            err(displays_as(eq("t/h has no link `Board`; it has Repo, Docs")))
        );
    }

    #[gtest]
    fn a_link_is_split_at_the_first_equals() {
        expect_that!(
            parse_link(" Search =https://example.com/?q=a=b"),
            ok(eq(&pair("Search", "https://example.com/?q=a=b")))
        );
    }

    #[gtest]
    fn a_link_needs_an_equals_and_a_name() {
        for raw in ["Repo", "=https://example.com", "  =https://example.com"] {
            expect_that!(parse_link(raw), err(contains_substring("--link takes NAME=URL")));
        }
    }
}
