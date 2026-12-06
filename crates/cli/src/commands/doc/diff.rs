//! `upheap doc diff <doc>`: what changed between two versions of a document, the latest and the one before unless
//! `--from` and `--to` say.
//!
//! One `GET` of the diff. The blocks print with a sign in the margin, and a changed block as a word diff in git's
//! markers when the server made one.

use api_types::audit::AuditDiffPieceKindDto;
use api_types::documents::{DocumentBlockChangeDto, DocumentDiffBlockDto, DocumentDiffDto};
use clap::Args;

use super::document_link;
use crate::commands::heap_api::HeapApi;
use crate::commands::item::common::locate_item;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::DocumentName;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct DiffArgs {
    /// The document: k3x9a.d1 or team/heap/k3x9a.d1
    #[arg(value_name = "DOCUMENT")]
    pub document: String,
    /// The older version. The one before --to without it
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub from: Option<u32>,
    /// The newer version. The latest without it
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub to: Option<u32>,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Prints the diff. `--quiet` prints the blocks only, without the header, and `--json` the server's body.
pub async fn run(args: DiffArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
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
    let read = api.get_document_diff(&at.key, name.number, args.from, args.to).await?;
    let diff = &read.value;
    match out.mode() {
        Mode::Json => out.json(&read.body)?,
        Mode::Quiet => print_lines(&render_blocks(&diff.blocks), out)?,
        Mode::Human => {
            out.line(&summary(&format!("{}.d{}", at.key, name.number), diff))?;
            if diff.from.title != diff.to.title {
                out.line(&format!("Title: {} → {}", diff.from.title, diff.to.title))?;
            }
            out.line(&document_link(&server, &heap, &at.key, name.number))?;
            out.line("")?;
            print_lines(&render_blocks(&diff.blocks), out)?;
        }
    }
    Ok(())
}

fn print_lines(lines: &[String], out: &mut Output) -> std::io::Result<()> {
    lines.iter().try_for_each(|line| out.line(line))
}

/// `k3x9a.d1  v2 → v3: 1 added, 1 removed, 2 changed`, or `no changes`.
fn summary(name: &str, diff: &DocumentDiffDto) -> String {
    let count = |change| diff.blocks.iter().filter(|block| block.change == change).count();
    let (added, removed, changed) = (
        count(DocumentBlockChangeDto::Added),
        count(DocumentBlockChangeDto::Removed),
        count(DocumentBlockChangeDto::Changed),
    );
    let versions = format!("{name}  v{} → v{}", diff.from.number, diff.to.number);
    if added + removed + changed == 0 {
        format!("{versions}: no changes")
    } else {
        format!("{versions}: {added} added, {removed} removed, {changed} changed")
    }
}

/// The lines of the blocks: each run of unchanged blocks folded to one line, every other block with its signed
/// lines, and a blank line between blocks and folds.
fn render_blocks(blocks: &[DocumentDiffBlockDto]) -> Vec<String> {
    let mut parts: Vec<Vec<String>> = Vec::new();
    let mut unchanged = 0;
    for block in blocks {
        if block.change == DocumentBlockChangeDto::Same {
            unchanged += 1;
            continue;
        }
        if unchanged > 0 {
            parts.push(vec![fold(unchanged)]);
            unchanged = 0;
        }
        parts.push(block_lines(block));
    }
    if unchanged > 0 {
        parts.push(vec![fold(unchanged)]);
    }
    parts.join(&String::new())
}

fn fold(count: usize) -> String {
    match count {
        1 => "… 1 unchanged block".to_owned(),
        count => format!("… {count} unchanged blocks"),
    }
}

fn block_lines(block: &DocumentDiffBlockDto) -> Vec<String> {
    match block.change {
        DocumentBlockChangeDto::Same => Vec::new(),
        DocumentBlockChangeDto::Added => signed('+', &block.text),
        DocumentBlockChangeDto::Removed => signed('-', &block.text),
        DocumentBlockChangeDto::Changed => match (&block.words, &block.old) {
            (Some(words), _) if words.spacing_only => vec!["~ (only spacing changed)".to_owned()],
            (Some(words), _) => {
                // The lines are the new text's. As the web app shows it, spacing changed beside a word edit has nothing
                // to see: a blank removed piece is left out and a blank added one is plain.
                let mut text = String::new();
                for piece in &words.pieces {
                    let blank = piece.text.trim().is_empty();
                    match piece.kind {
                        AuditDiffPieceKindDto::Same => text.push_str(&piece.text),
                        AuditDiffPieceKindDto::Removed if blank => {}
                        // On one line, so the lines stay the new text's.
                        AuditDiffPieceKindDto::Removed => {
                            text.push_str(&format!("[-{}-]", piece.text.replace('\n', " ")))
                        }
                        AuditDiffPieceKindDto::Added if blank => text.push_str(&piece.text),
                        AuditDiffPieceKindDto::Added => text.push_str(&marked("{+", "+}", &piece.text)),
                    }
                }
                signed('~', &text)
            }
            (None, old) => {
                let mut lines = old.iter().flat_map(|old| signed('-', &old.text)).collect::<Vec<_>>();
                lines.extend(signed('+', &block.text));
                lines
            }
        },
    }
}

/// `text` between `open` and `close`, closed at the end of each line and opened again on the next.
fn marked(open: &str, close: &str, text: &str) -> String {
    text.split('\n')
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{open}{line}{close}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each line of `text` behind `sign` and a space, tabs as four spaces. The blank lines a block ends with, which the
/// server keeps in its text, are left off.
fn signed(sign: char, text: &str) -> Vec<String> {
    text.trim_end_matches('\n')
        .lines()
        .map(|line| match line {
            "" => sign.to_string(),
            line => format!("{sign} {}", line.replace('\t', "    ")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use api_types::audit::{AuditDiffPieceDto, AuditTextDiffDto};
    use api_types::documents::DocumentBlockKindDto;
    use googletest::prelude::*;

    use super::*;

    fn block(
        change: DocumentBlockChangeDto,
        text: &str,
        words: Option<Vec<(AuditDiffPieceKindDto, &str)>>,
    ) -> DocumentDiffBlockDto {
        DocumentDiffBlockDto {
            change,
            key: "b".to_owned(),
            kind: DocumentBlockKindDto::Paragraph,
            text: text.to_owned(),
            old: None,
            words: words.map(|pieces| AuditTextDiffDto {
                pieces: pieces
                    .into_iter()
                    .map(|(kind, text)| AuditDiffPieceDto {
                        kind,
                        text: text.to_owned(),
                    })
                    .collect(),
                spacing_only: false,
            }),
        }
    }

    #[gtest]
    fn a_removed_piece_spanning_a_line_break_stays_on_one_line() {
        let changed = block(
            DocumentBlockChangeDto::Changed,
            "keep new",
            Some(vec![
                (AuditDiffPieceKindDto::Same, "keep "),
                (AuditDiffPieceKindDto::Removed, "a\nb"),
                (AuditDiffPieceKindDto::Added, "new"),
            ]),
        );

        expect_that!(render_blocks(&[changed]), elements_are![eq("~ keep [-a b-]{+new+}")]);
    }

    /// A changed block with the word diff the server makes from `old` to `new`.
    fn changed(old: &str, new: &str) -> DocumentDiffBlockDto {
        let mut block = block(DocumentBlockChangeDto::Changed, new, None);
        block.words = domain::text_diff::diff_words(old, new, None).map(Into::into);
        block
    }

    #[gtest]
    fn a_rewrapped_paragraph_keeps_the_new_line_breaks_and_marks_only_the_words() {
        let rewrapped = changed(
            "one two three four\nfive six seven eight",
            "one two three four five\nsix seven nine eight",
        );

        expect_that!(
            render_blocks(&[rewrapped]),
            elements_are![eq("~ one two three four five"), eq("~ six seven {+nine +}eight")]
        );
    }

    #[gtest]
    fn a_word_moved_over_a_line_break_shows_in_the_new_lines() {
        let moved = changed("one two three\nfour", "one two\nthree four");

        expect_that!(
            render_blocks(&[moved]),
            elements_are![eq("~ one two[- three -]"), eq("~ {+three +}four")]
        );
    }

    #[gtest]
    fn a_change_of_spacing_alone_says_so() {
        let respaced = changed("one two three four", "one  two three four");

        expect_that!(
            render_blocks(&[respaced]),
            elements_are![eq("~ (only spacing changed)")]
        );
    }

    #[gtest]
    fn a_run_of_unchanged_blocks_folds_to_one_line() {
        let same = || block(DocumentBlockChangeDto::Same, "x", None);
        let added = block(DocumentBlockChangeDto::Added, "y", None);

        expect_that!(
            render_blocks(&[same(), same(), added, same()]),
            elements_are![
                eq("… 2 unchanged blocks"),
                eq(""),
                eq("+ y"),
                eq(""),
                eq("… 1 unchanged block")
            ]
        );
    }
}
