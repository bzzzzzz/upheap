//! `upheap doc list <item>`: the documents on an item, oldest first.
//!
//! One `GET` of the item's documents.

use api_types::documents::DocumentListDto;
use clap::Args;

use super::document_rows;
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::ItemName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ListArgs {
    /// The item: its key, team/heap/key, or a link to it
    #[arg(value_name = "ITEM")]
    pub item: String,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Prints the documents. `--quiet` prints their names, one per line, and `--json` the server's body.
pub async fn run(args: ListArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = ItemName::parse(&args.item)?;
    let at = locate_item(&args.item, name, args.heap.name.as_deref(), app)?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    let list = api.get_documents::<DocumentListDto>(&args.item, &at.key, None).await?;
    let marks = api
        .run_marks(app, &args.item, &at.key, out.mode() == Mode::Human)
        .await?;
    let key = &at.key;
    match out.mode() {
        Mode::Json => out.json(&list.body)?,
        Mode::Quiet => {
            for document in &list.value.documents {
                out.line(&format!("{key}.d{}", document.number))?;
            }
        }
        Mode::Human => {
            if list.value.documents.is_empty() {
                out.line(&format!("No documents on {key}."))?;
            }
            for line in out.render_table(&document_rows(key, &list.value.documents, marks)) {
                out.table_line("", &line)?;
            }
        }
    }
    Ok(())
}
