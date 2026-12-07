//! `upheap doc revise <doc> --file <FILE|->`: publish the next version of a document.
//!
//! The local images the document names are uploaded first (see `images`). Then one `POST`, with no read before it:
//! the server owns every rule, and a `404` is the item or the document not being there.

use clap::Args;

use super::images::upload_local_images;
use super::{document_link, read_publication};
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::DocumentName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ReviseArgs {
    /// The document: k3x9a.d1 or team/heap/k3x9a.d1
    #[arg(value_name = "DOCUMENT")]
    pub document: String,
    /// Read the Markdown from this file, or from stdin for `-`
    #[arg(long, value_name = "FILE")]
    pub file: String,
    /// The title. Without it, the first `# ` heading of the file
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Publishes the version. Human output names it and gives the document's link; `--quiet` prints the document's name
/// and `--json` the server's body.
pub async fn run(args: ReviseArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = DocumentName::parse(&args.document)?;
    let at = locate_item(&name.item_typed, name.item.clone(), args.heap.name.as_deref(), app)?;
    let (mut publication, base_dir) = read_publication(&args.file, args.title, app).await?;
    let server = app.server(&args.shared)?;
    let client = app.client(server.clone())?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    publication.source = upload_local_images(
        &api,
        &name.item_typed,
        &at.key,
        &base_dir,
        &app.env,
        &publication.source,
    )
    .await?;
    let published = api
        .post_document(&name.item_typed, &at.key, Some(name.number), &publication)
        .await?;
    let document = format!("{}.d{}", at.key, name.number);
    match out.mode() {
        Mode::Json => out.json(&published.body)?,
        Mode::Quiet => out.line(&document)?,
        Mode::Human => out.line(&format!(
            "Published {document} v{}: {}",
            published.value.number,
            document_link(&server, &heap, &at.key, name.number)
        ))?,
    }
    Ok(())
}
