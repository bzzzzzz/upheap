//! `upheap doc show <doc>`: one version of a document, the latest unless `--version` says.
//!
//! One `GET` of the version. The source is printed as published, or as the blocks it was split into.

use api_types::documents::{DocumentBlockKindDto, DocumentVersionDto};
use clap::Args;

use super::{document_link, publisher};
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::DocumentName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ShowArgs {
    /// The document: k3x9a.d1 or team/heap/k3x9a.d1
    #[arg(value_name = "DOCUMENT")]
    pub document: String,
    /// The version to read. The latest without it
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub version: Option<u32>,
    /// Print the blocks the source is split into, with their keys and kinds, instead of the source
    #[arg(long)]
    pub blocks: bool,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Prints the version. `--quiet` prints the source only, byte for byte when piped, and `--json` the server's body.
pub async fn run(args: ShowArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = DocumentName::parse(&args.document)?;
    let at = locate_item(&name.item_typed, name.item.clone(), args.heap.name.as_deref(), app)?;
    let server = app.server(&args.shared)?;
    let client = app.client(server.clone())?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    let read = api
        .get_documents::<DocumentVersionDto>(&name.item_typed, &at.key, Some((name.number, args.version)))
        .await?;
    let marks = api
        .run_marks(app, &name.item_typed, &at.key, out.mode() == Mode::Human)
        .await?;
    let version = &read.value;
    match out.mode() {
        Mode::Json => out.json(&read.body)?,
        Mode::Quiet => out.verbatim(&version.source)?,
        Mode::Human => {
            out.line(&format!("{}.d{}  {}", at.key, name.number, version.title))?;
            out.line(&format!(
                "v{} of {} · {}, {}",
                version.number,
                version.document.versions.len(),
                publisher(version.created_by.as_ref(), version.run_id, marks),
                version.created_label
            ))?;
            out.line(&document_link(&server, &heap, &at.key, name.number))?;
            out.line("")?;
            if args.blocks {
                print_blocks(version, out)?;
            } else {
                out.verbatim(&version.source)?;
            }
        }
    }
    Ok(())
}

/// Each block as `[key] kind` and its text indented four spaces, with a blank line between blocks.
fn print_blocks(version: &DocumentVersionDto, out: &mut Output) -> std::io::Result<()> {
    for (index, block) in version.blocks.iter().enumerate() {
        if index > 0 {
            out.line("")?;
        }
        out.line(&format!("[{}] {}", block.key, kind_name(block.kind)))?;
        for line in block.text.lines() {
            out.line(&format!("    {}", line.replace('\t', "    ")))?;
        }
    }
    Ok(())
}

fn kind_name(kind: DocumentBlockKindDto) -> &'static str {
    match kind {
        DocumentBlockKindDto::Heading => "heading",
        DocumentBlockKindDto::Paragraph => "paragraph",
        DocumentBlockKindDto::List => "list",
        DocumentBlockKindDto::Table => "table",
        DocumentBlockKindDto::Code => "code",
        DocumentBlockKindDto::Mermaid => "mermaid",
        DocumentBlockKindDto::Chart => "chart",
        DocumentBlockKindDto::Frame => "frame",
        DocumentBlockKindDto::Quote => "quote",
        DocumentBlockKindDto::Rule => "rule",
        DocumentBlockKindDto::Html => "html",
        DocumentBlockKindDto::Unknown => "unknown",
    }
}
