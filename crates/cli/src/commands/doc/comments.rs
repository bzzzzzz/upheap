//! `upheap doc comments <doc> [--since-version <N>]`: the comments on a document, in threads.
//!
//! One `GET` of the document's comments, which with `--since-version` the server limits to the threads with a comment
//! made since that version was published. It sends them flat, in number order; threads are grouped here.

use api_types::documents::{DocumentCommentDto, DocumentCommentListDto};
use clap::Args;

use crate::commands::comment::entry_lines;
use crate::commands::doc::AuthorMarks;
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::DocumentName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

/// The most characters of a block's first line that a thread quotes.
const QUOTE_CHARS: usize = 100;

#[derive(Args, Debug)]
pub struct CommentsArgs {
    /// The document: k3x9a.d1 or team/heap/k3x9a.d1
    #[arg(value_name = "DOCUMENT")]
    pub document: String,
    /// Only the threads with a comment, a reply included, made since this version was published; each in full
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub since_version: Option<u32>,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// A thread: its root, then its replies in number order.
struct Thread<'a> {
    root: &'a DocumentCommentDto,
    replies: Vec<&'a DocumentCommentDto>,
}

/// Prints the threads. `--quiet` prints the roots' numbers, `c3` one per line, and `--json` the server's body, whole.
pub async fn run(args: CommentsArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = DocumentName::parse(&args.document)?;
    let at = locate_item(&name.item_typed, name.item.clone(), args.heap.name.as_deref(), app)?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    let list = api
        .get_document_comments(&at.key, name.number, args.since_version)
        .await?;
    let marks = api
        .run_marks(app, &name.item_typed, &at.key, out.mode() == Mode::Human)
        .await?;
    let threads = threads(&list.value);
    let document = format!("{}.d{}", at.key, name.number);
    match out.mode() {
        Mode::Json => out.json(&list.body)?,
        Mode::Quiet => {
            for thread in &threads {
                out.line(&format!("c{}", thread.root.number))?;
            }
        }
        Mode::Human => {
            if threads.is_empty() {
                out.line(&match args.since_version {
                    Some(version) => format!("No comments on {document} since v{version}."),
                    None => format!("No comments on {document}."),
                })?;
            }
            for (index, thread) in threads.iter().enumerate() {
                if index > 0 {
                    out.line("")?;
                }
                for line in thread_lines(thread, marks) {
                    out.line(&line)?;
                }
            }
        }
    }
    Ok(())
}

/// The threads of `list` in the order of their roots.
fn threads(list: &DocumentCommentListDto) -> Vec<Thread<'_>> {
    list.comments
        .iter()
        .filter(|comment| comment.reply_to.is_none())
        .map(|root| Thread {
            root,
            replies: list
                .comments
                .iter()
                .filter(|reply| reply.reply_to == Some(root.number))
                .collect(),
        })
        .collect()
}

/// A thread as lines: its head, the quote of its block, the root and the replies indented two spaces more, their
/// authors marked as `marks` says.
fn thread_lines(thread: &Thread<'_>, marks: AuthorMarks) -> Vec<String> {
    let root = thread.root;
    let place = match &root.block {
        Some(key) => format!("[{key}]"),
        None => "the document".to_owned(),
    };
    let mut lines = vec![format!("c{}  on {place} · v{}", root.number, root.version)];
    if let Some(text) = &root.block_text {
        lines.push(format!("    > {}", quote(text)));
    }
    for (comment, indent) in std::iter::once((root, "")).chain(thread.replies.iter().map(|reply| (*reply, "  "))) {
        for line in entry_lines(
            comment.number,
            comment.created_by.as_ref(),
            comment.run_id,
            &comment.created_label,
            &comment.body,
            marks,
        ) {
            lines.push(if line.is_empty() {
                line
            } else {
                format!("{indent}{line}")
            });
        }
    }
    lines
}

/// The first line of a block's text, cut to [`QUOTE_CHARS`] characters with `…`.
fn quote(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").replace('\t', "    ");
    let first = first.trim_end();
    if first.chars().count() > QUOTE_CHARS {
        format!("{}…", first.chars().take(QUOTE_CHARS).collect::<String>())
    } else {
        first.to_owned()
    }
}
