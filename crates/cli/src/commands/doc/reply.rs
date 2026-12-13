//! `upheap doc reply <doc> <comment> (<TEXT> | --file <FILE|->)`: reply in the thread of a comment on a document.
//!
//! One `POST`, with no read before it. The server answers with the number of the reply and every comment of the
//! document; a reply to a reply goes in the root's thread, which the new comment's `reply_to` says.

use api_types::documents::AddDocumentReplyDto;
use clap::Args;

use super::comment::comment_text;
use super::parse_comment_number;
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::DocumentName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ReplyArgs {
    /// The document: k3x9a.d1 or team/heap/k3x9a.d1
    #[arg(value_name = "DOCUMENT")]
    pub document: String,
    /// The comment to reply to: c3 or 3. A reply to a reply goes in the same thread
    #[arg(value_name = "COMMENT", value_parser = parse_comment_number)]
    pub comment: u32,
    /// The reply: Markdown, up to 20,000 characters. Or use --file
    #[arg(value_name = "TEXT", conflicts_with = "file", required_unless_present = "file")]
    pub text: Option<String>,
    /// Read the reply from this file, or from stdin for `-`. Up to 20,000 characters
    #[arg(long, value_name = "FILE")]
    pub file: Option<String>,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Adds the reply. Human output names it and its thread; `--quiet` prints its number and `--json` the server's body.
pub async fn run(args: ReplyArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = DocumentName::parse(&args.document)?;
    let at = locate_item(&name.item_typed, name.item.clone(), args.heap.name.as_deref(), app)?;
    let body = comment_text(args.text, args.file.as_deref(), app).await?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    let added = api
        .post_document_comment(&at.key, name.number, Some(args.comment), &AddDocumentReplyDto { body })
        .await?;
    let number = added.value.added;
    let reply = added.value.comments.iter().find(|comment| comment.number == number);
    match out.mode() {
        Mode::Json => out.json(&added.body)?,
        Mode::Quiet => out.line(&format!("c{number}"))?,
        Mode::Human => out.line(&format!(
            "Replied on {}.d{} (c{number}, in c{}'s thread).",
            at.key,
            name.number,
            reply.and_then(|reply| reply.reply_to).unwrap_or(number)
        ))?,
    }
    Ok(())
}
