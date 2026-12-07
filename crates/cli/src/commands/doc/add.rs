//! `upheap doc add <item> --file <FILE|->`: publish a document on an item, as its version 1.
//!
//! The local images the document names are uploaded first (see `images`). Then one `POST`, with no read before it:
//! the server owns every rule (the title, a source that isn't blank, an unarchived heap).

use clap::Args;

use super::images::upload_local_images;
use super::{document_link, read_publication};
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::ItemName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct AddArgs {
    /// The item: its key, team/heap/key, or a link to it
    #[arg(value_name = "ITEM")]
    pub item: String,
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

/// Publishes the document. Human output names it and gives its link; `--quiet` prints its name and `--json` the
/// server's body.
pub async fn run(args: AddArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = ItemName::parse(&args.item)?;
    let at = locate_item(&args.item, name, args.heap.name.as_deref(), app)?;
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
    publication.source =
        upload_local_images(&api, &args.item, &at.key, &base_dir, &app.env, &publication.source).await?;
    let published = api.post_document(&args.item, &at.key, None, &publication).await?;
    let number = published.value.document.number;
    let name = format!("{}.d{number}", at.key);
    match out.mode() {
        Mode::Json => out.json(&published.body)?,
        Mode::Quiet => out.line(&name)?,
        Mode::Human => out.line(&format!(
            "Published {name} v{}: {}",
            published.value.number,
            document_link(&server, &heap, &at.key, number)
        ))?,
    }
    Ok(())
}
