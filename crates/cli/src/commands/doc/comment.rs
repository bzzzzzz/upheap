//! `upheap doc comment <doc> [--block <KEY>] [--version <N>] --file <FILE|->`: comment on a document, on one of its
//! blocks or on the whole of it.
//!
//! One `POST`, with no read before it: the server owns every rule (the text, the version and the block existing, an
//! unarchived heap), and it answers with every comment of the document, whose newest, the one with the highest
//! number, is the one added.

use api_types::documents::{AddDocumentCommentDto, DocumentCommentListDto};
use clap::Args;

use crate::commands::heap_api::{HeapApi, read_text_file};
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::DocumentName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct CommentArgs {
    /// The document: k3x9a.d1 or team/heap/k3x9a.d1
    #[arg(value_name = "DOCUMENT")]
    pub document: String,
    /// Comment on the block with this key (see `doc show --blocks`). On the whole document without it
    #[arg(long, value_name = "KEY")]
    pub block: Option<String>,
    /// The version the comment is made on, which the block must be of. The latest without it
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(std::num::NonZeroU32))]
    pub version: Option<std::num::NonZeroU32>,
    /// Read the comment from this file, or from stdin for `-`: Markdown, up to 20,000 characters
    #[arg(long, value_name = "FILE")]
    pub file: String,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Adds the comment. Human output names it; `--quiet` prints its number and `--json` the server's body.
pub async fn run(args: CommentArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = DocumentName::parse(&args.document)?;
    let at = locate_item(&name.item_typed, name.item.clone(), args.heap.name.as_deref(), app)?;
    let body = read_text_file(&args.file, "--file", app).await?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    let request = AddDocumentCommentDto {
        body,
        version: args.version,
        block: args.block,
    };
    let added = api.post_document_comment(&at.key, name.number, None, &request).await?;
    report(&added.value, &added.body, &format!("{}.d{}", at.key, name.number), out)
}

/// Says what was added, which has the highest number, since numbers only grow.
fn report(list: &DocumentCommentListDto, body: &str, document: &str, out: &mut Output) -> Result<(), CliError> {
    let number = list.comments.iter().map(|comment| comment.number).max();
    match (out.mode(), number) {
        (Mode::Json, _) => out.json(body)?,
        (Mode::Quiet, Some(number)) => out.line(&format!("c{number}"))?,
        (Mode::Human, Some(number)) => out.line(&format!("Commented on {document} (c{number})."))?,
        (Mode::Quiet | Mode::Human, None) => {}
    }
    Ok(())
}
