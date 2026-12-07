//! Documents of an item: Markdown that an agent publishes for the team to read.
//!
//! A document is named by its item's key and its number, as `k3x9a.d1`, and has versions numbered from 1. Both are
//! append-only: a version is its title and its source as sent, and nothing about a document is changed or deleted
//! after it is published, so there is no `version` to check (architecture.md, Data model).
//!
//! A version's source is split into its top-level blocks, each with a key from a hash of its text. The split is done
//! once, when the version is published, and stored with it: a block's place in the source and its key never move,
//! even if the Markdown parser is upgraded and would split the same source differently later.

use std::collections::HashMap;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use sha2::{Digest, Sha256};

use crate::chart::check_charts;
use crate::comment::CommentBody;
use crate::ids::coded_enum;
use crate::item::Title;
use crate::text::parse_positive;
use crate::validation::Field;
use crate::{DocumentCommentId, DocumentId, DocumentVersionId, ItemId, RunId, Timestamp, UserId, ValidationError};

/// Declares a number that is given when a row is added, never changes or repeats, and starts at 1.
macro_rules! number_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u32);

        impl $name {
            pub const FIRST: Self = Self(1);

            /// `None` for zero.
            pub const fn new(value: u32) -> Option<Self> {
                if value == 0 { None } else { Some(Self(value)) }
            }

            /// `None` unless `raw` is a positive integer written in digits.
            pub fn parse(raw: &str) -> Option<Self> {
                parse_positive(raw).and_then(Self::new)
            }

            pub const fn get(self) -> u32 {
                self.0
            }

            /// The number after the highest of `existing`, or the first when there are none, so numbers are never
            /// reused. Saturates instead of wrapping, which nothing real reaches.
            pub fn after(existing: impl IntoIterator<Item = Self>) -> Self {
                existing
                    .into_iter()
                    .max()
                    .map_or(Self::FIRST, |highest| Self(highest.0.saturating_add(1)))
            }
        }

        impl From<std::num::NonZeroU32> for $name {
            fn from(value: std::num::NonZeroU32) -> Self {
                Self(value.get())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

number_type!(
    /// A document's number within its item, as in `k3x9a.d1`.
    DocumentNumber
);
number_type!(
    /// A version's number within its document.
    VersionNumber
);
number_type!(
    /// A comment's number within its document, as in `k3x9a.d1 c3`.
    DocumentCommentNumber
);

/// A document of an item. Who made it and when are its first version's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub id: DocumentId,
    pub item_id: ItemId,
    pub number: DocumentNumber,
}

/// What a version has besides its source and blocks, which are read and written apart from it: they can be large.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentVersion {
    pub id: DocumentVersionId,
    pub document_id: DocumentId,
    pub number: VersionNumber,
    pub title: Title,
    pub created_by: UserId,
    pub created_at: Timestamp,
    /// The run an agent published it in. `None` for a version a person published themselves.
    pub run_id: Option<RunId>,
}

/// A comment on a document: a thread root, or a reply in a root's thread. Append-only like the rest of a document,
/// so it has no `version` to check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentComment {
    pub id: DocumentCommentId,
    pub document_id: DocumentId,
    pub number: DocumentCommentNumber,
    /// The version it was made on: for a root, the one its block is of; for a reply, the latest when it was posted.
    pub version_id: DocumentVersionId,
    /// The key of the block a root is on, in `version_id`'s version. `None` on a root on the whole document and on
    /// every reply.
    pub block: Option<BlockKey>,
    /// The root of the thread a reply is in. `None` on a root. A reply is never to a reply.
    pub reply_to: Option<DocumentCommentNumber>,
    pub body: CommentBody,
    pub created_by: UserId,
    pub created_at: Timestamp,
    /// The run an agent wrote it in. `None` for a comment a person wrote themselves.
    pub run_id: Option<RunId>,
}

coded_enum! {
    /// What a top-level block of a document is.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BlockKind {
        Heading = "heading",
        Paragraph = "paragraph",
        List = "list",
        Table = "table",
        Code = "code",
        /// A fenced code block whose info string starts with `mermaid`.
        Mermaid = "mermaid",
        /// A fenced code block whose info string starts with `chart`, checked when the version is published.
        Chart = "chart",
        /// A fenced code block whose info string starts with `html`: a mockup or widget the web app draws live in a
        /// sandboxed frame. It is `frame` and not `html` because `html` is the kind of raw HTML, shown as text.
        Frame = "frame",
        Quote = "quote",
        Rule = "rule",
        Html = "html",
    }
}

/// A block's key: 12 hex characters of a hash of the block's text, with `-2`, `-3` for a repeat in the same version.
/// A block whose text didn't change keeps its key in the next version.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlockKey(String);

impl BlockKey {
    /// A key as stored or computed; it isn't checked.
    pub fn new(key: String) -> Self {
        Self(key)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The hash of the block's text, without the `-2`, `-3` of a repeat. A repeated block's suffix moves when a copy
    /// is added or removed before it, so the hash is what stays the same for unchanged text.
    pub fn text_hash(&self) -> &str {
        self.0.split_once('-').map_or(&self.0, |(hash, _)| hash)
    }
}

impl std::fmt::Display for BlockKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A top-level block of a version's source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The block's index in the version, from 0.
    pub place: u32,
    pub kind: BlockKind,
    /// Byte offsets of the block's text in the version's source.
    pub start: usize,
    pub end: usize,
    pub key: BlockKey,
}

impl Block {
    /// The block's slice of `source`, the source it was split from. `None` if the range doesn't fit it.
    pub fn text<'a>(&self, source: &'a str) -> Option<&'a str> {
        source.get(self.start..self.end)
    }
}

/// A version to publish: its title, its source as sent, and the blocks the source splits into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDocumentVersion {
    pub title: Title,
    pub source: String,
    pub blocks: Vec<Block>,
}

impl NewDocumentVersion {
    /// Checks the title, then the source's length, then its blocks ([`split_blocks`]) and their number, then its charts and HTML blocks. The source is kept exactly as sent.
    pub fn parse(title: &str, source: &str) -> Result<Self, ValidationError> {
        let title = Title::parse(title)?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err(ValidationError::TooManyBytes {
                field: Field::Source,
                max: MAX_SOURCE_BYTES,
            });
        }
        let blocks = split_blocks(source)?;
        if blocks.len() > MAX_BLOCKS {
            return Err(ValidationError::TooManyBlocks { max: MAX_BLOCKS });
        }
        check_charts(source, &blocks)?;
        check_html_sizes(source, &blocks)?;
        Ok(Self {
            title,
            blocks,
            source: source.to_owned(),
        })
    }
}

/// The most bytes a version's source may have.
pub const MAX_SOURCE_BYTES: usize = 1_048_576;

/// The most documents an item may have. Listing an item's documents reads every one with every version summary.
pub const MAX_DOCUMENTS: usize = 50;

/// The most versions a document may have. Nothing is deleted, so this bounds what one document stores, and what
/// listing an item's documents reads.
pub const MAX_VERSIONS: usize = 500;

/// The most top-level blocks a version may have. The diff between two versions is quadratic in their blocks, and every
/// block is a row written per version.
pub const MAX_BLOCKS: usize = 2_000;

const KEY_HEX_CHARS: usize = 12;

/// Splits `source` into its top-level blocks, in source order. Fails with [`ValidationError::Empty`] when there are
/// none, as for a source that is blank. An image is inline text of its block, so a paragraph holding one stays a
/// paragraph.
pub fn split_blocks(source: &str) -> Result<Vec<Block>, ValidationError> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut ranges: Vec<(BlockKind, usize, usize)> = Vec::new();
    let mut open: Option<(BlockKind, usize)> = None;
    let mut depth = 0_usize;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    open = Some((tag_kind(&tag), line_start(source, range.start)));
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && let Some((kind, start)) = open.take()
                {
                    ranges.push((kind, start, range.end));
                }
            }
            Event::Rule if depth == 0 => ranges.push((BlockKind::Rule, line_start(source, range.start), range.end)),
            _ => {}
        }
    }
    if ranges.is_empty() {
        return Err(ValidationError::Empty { field: Field::Source });
    }
    let mut seen: HashMap<String, u32> = HashMap::new();
    Ok(ranges
        .into_iter()
        .zip(0..)
        .map(|((kind, start, end), place)| Block {
            place,
            kind,
            start,
            end,
            key: unique_key(&mut seen, hash_key(&source[start..end])),
        })
        .collect())
}

/// The kind of the block a top-level `tag` opens. The parser options in [`split_blocks`] leave out the tags that
/// aren't listed, so none of them starts a block.
fn tag_kind(tag: &Tag<'_>) -> BlockKind {
    match tag {
        Tag::Heading { .. } => BlockKind::Heading,
        Tag::List(_) => BlockKind::List,
        Tag::Table(_) => BlockKind::Table,
        Tag::BlockQuote(_) => BlockKind::Quote,
        Tag::HtmlBlock => BlockKind::Html,
        Tag::CodeBlock(CodeBlockKind::Fenced(info)) if is_mermaid(info) => BlockKind::Mermaid,
        Tag::CodeBlock(CodeBlockKind::Fenced(info)) if is_chart(info) => BlockKind::Chart,
        Tag::CodeBlock(CodeBlockKind::Fenced(info)) if is_html(info) => BlockKind::Frame,
        Tag::CodeBlock(_) => BlockKind::Code,
        _ => BlockKind::Paragraph,
    }
}

/// The start of the line `start` is on. The parser's range for an indented code block starts after its first line's
/// indent, which the block's text needs to render as code.
fn line_start(source: &str, start: usize) -> usize {
    source[..start].rfind('\n').map_or(0, |index| index + 1)
}

fn is_mermaid(info: &str) -> bool {
    first_word_is(info, "mermaid")
}

fn is_chart(info: &str) -> bool {
    first_word_is(info, "chart")
}

fn is_html(info: &str) -> bool {
    first_word_is(info, "html")
}

fn first_word_is(info: &str, word: &str) -> bool {
    info.split_whitespace()
        .next()
        .is_some_and(|first| first.eq_ignore_ascii_case(word))
}

/// The text between the fence lines of a fenced code block `text`.
pub fn fence_content(text: &str) -> String {
    Parser::new(text)
        .filter_map(|event| match event {
            Event::Text(content) => Some(content.into_string()),
            _ => None,
        })
        .collect()
}

/// The most bytes an HTML block's whole fence may hold.
const MAX_HTML_BLOCK_BYTES: usize = 262_144;

/// Checks the size of every `frame` block of `source`, which `blocks` were split from. Fails with
/// [`ValidationError::HtmlTooLarge`], one problem per too big block, in source order, each naming the 1-based line of
/// the block's opening fence.
fn check_html_sizes(source: &str, blocks: &[Block]) -> Result<(), ValidationError> {
    let problems: Vec<String> = blocks
        .iter()
        .filter(|block| block.kind == BlockKind::Frame && block.end - block.start > MAX_HTML_BLOCK_BYTES)
        .map(|block| {
            let line = source[..block.start].matches('\n').count() + 1;
            let kb = (block.end - block.start).div_ceil(1024);
            format!("html block at line {line} is {kb} KB; a block may hold at most 256 KB")
        })
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(ValidationError::HtmlTooLarge { problems })
    }
}

/// The first [`KEY_HEX_CHARS`] hex characters of the SHA-256 of `text` without its trailing whitespace.
fn hash_key(text: &str) -> String {
    Sha256::digest(text.trim_end().as_bytes())
        .iter()
        .take(KEY_HEX_CHARS / 2)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `key`, or `key-2`, `key-3` for its second and third use among the keys `seen` so far.
fn unique_key(seen: &mut HashMap<String, u32>, key: String) -> BlockKey {
    let count = seen.entry(key.clone()).or_insert(0);
    *count += 1;
    BlockKey::new(if *count == 1 { key } else { format!("{key}-{count}") })
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    const EVERY_KIND: &str = "# Title\n\nA paragraph.\n\n- one\n- two\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\
        ```rust\nlet x = 1;\n```\n\n```mermaid\ngraph TD; A-->B\n```\n\n```Mermaid graph\nA-->C\n```\n\n```Chart\n{}\n```\n\n```HTML\n<b>x</b>\n```\n\n    indented\n\n\
        > quoted\n\n---\n\n<div>raw</div>\n";

    fn blocks(source: &str) -> Vec<Block> {
        split_blocks(source).expect("valid source")
    }

    fn texts<'a>(source: &'a str, blocks: &[Block]) -> Vec<&'a str> {
        blocks
            .iter()
            .map(|block| block.text(source).expect("in range").trim_end())
            .collect()
    }

    #[gtest]
    fn every_kind_is_found_in_source_order() {
        let found = blocks(EVERY_KIND);

        expect_that!(
            found.iter().map(|block| block.kind).collect::<Vec<_>>(),
            elements_are![
                eq(&BlockKind::Heading),
                eq(&BlockKind::Paragraph),
                eq(&BlockKind::List),
                eq(&BlockKind::Table),
                eq(&BlockKind::Code),
                eq(&BlockKind::Mermaid),
                eq(&BlockKind::Mermaid),
                eq(&BlockKind::Chart),
                eq(&BlockKind::Frame),
                eq(&BlockKind::Code),
                eq(&BlockKind::Quote),
                eq(&BlockKind::Rule),
                eq(&BlockKind::Html),
            ]
        );
        expect_that!(
            texts(EVERY_KIND, &found),
            elements_are![
                eq(&"# Title"),
                eq(&"A paragraph."),
                eq(&"- one\n- two"),
                eq(&"| a | b |\n|---|---|\n| 1 | 2 |"),
                eq(&"```rust\nlet x = 1;\n```"),
                eq(&"```mermaid\ngraph TD; A-->B\n```"),
                eq(&"```Mermaid graph\nA-->C\n```"),
                eq(&"```Chart\n{}\n```"),
                eq(&"```HTML\n<b>x</b>\n```"),
                eq(&"    indented"),
                eq(&"> quoted"),
                eq(&"---"),
                eq(&"<div>raw</div>"),
            ]
        );
        expect_that!(
            found.iter().map(|block| block.place).collect::<Vec<_>>(),
            elements_are![
                eq(&0),
                eq(&1),
                eq(&2),
                eq(&3),
                eq(&4),
                eq(&5),
                eq(&6),
                eq(&7),
                eq(&8),
                eq(&9),
                eq(&10),
                eq(&11),
                eq(&12)
            ]
        );
    }

    /// An `html` fence of exactly `bytes` bytes, with no line after it.
    fn html_fence(bytes: usize) -> String {
        let filler = bytes - "```html\n\n```".len();
        format!("```html\n{}\n```", "x".repeat(filler))
    }

    #[gtest]
    fn an_html_block_may_hold_exactly_256_kb() {
        let source = html_fence(MAX_HTML_BLOCK_BYTES);

        expect_that!(NewDocumentVersion::parse("T", &source), ok(anything()));
    }

    #[gtest]
    fn an_html_block_one_byte_over_is_refused_with_its_line_and_size() {
        let source = format!("Text.\n\n{}", html_fence(MAX_HTML_BLOCK_BYTES + 1));

        expect_that!(
            NewDocumentVersion::parse("T", &source),
            err(matches_pattern!(ValidationError::HtmlTooLarge {
                problems: elements_are![eq("html block at line 3 is 257 KB; a block may hold at most 256 KB")]
            }))
        );
    }

    #[gtest]
    fn two_too_big_html_blocks_are_two_problems_in_order() {
        let big = html_fence(MAX_HTML_BLOCK_BYTES + 1);
        let source = format!("{big}\n\nText.\n\n{big}");

        let problems = match NewDocumentVersion::parse("T", &source) {
            Err(ValidationError::HtmlTooLarge { problems }) => problems,
            other => panic!("expected HtmlTooLarge, got {other:?}"),
        };

        expect_that!(
            problems,
            elements_are![
                eq("html block at line 1 is 257 KB; a block may hold at most 256 KB"),
                eq("html block at line 7 is 257 KB; a block may hold at most 256 KB")
            ]
        );
    }

    #[gtest]
    fn a_nested_list_or_a_code_block_in_a_quote_is_one_block() {
        let source = "- one\n  - nested\n- two\n\n> quoted\n>\n> ```\n> code\n> ```\n";

        let found = blocks(source);

        expect_that!(
            found.iter().map(|block| block.kind).collect::<Vec<_>>(),
            elements_are![eq(&BlockKind::List), eq(&BlockKind::Quote)]
        );
    }

    #[gtest]
    fn an_unchanged_block_keeps_its_key_when_others_change() {
        let before = blocks("One.\n\nTwo.\n\nThree.\n");

        let edited = blocks("One.\n\nTwo, edited.\n\nThree.\n");
        let inserted = blocks("New.\n\nOne.\n\nTwo.\n\nThree.\n");
        let removed = blocks("One.\n\nThree.\n");

        expect_that!(edited[0].key, eq(&before[0].key));
        expect_that!(edited[1].key, not(eq(&before[1].key)));
        expect_that!(edited[2].key, eq(&before[2].key));
        expect_that!(inserted[1].key, eq(&before[0].key));
        expect_that!(inserted[3].key, eq(&before[2].key));
        expect_that!(removed[1].key, eq(&before[2].key));
    }

    #[gtest]
    fn a_key_is_twelve_hex_characters_of_the_trimmed_text() {
        let found = blocks("Hello\n");

        // sha256("Hello")
        expect_that!(found[0].key.as_str(), eq("185f8db32271"));
    }

    #[gtest]
    fn identical_blocks_get_a_numbered_suffix() {
        let found = blocks("---\n\nSame.\n\n---\n\nSame.\n\n---\n");

        let keys: Vec<&str> = found.iter().map(|block| block.key.as_str()).collect();

        expect_that!(keys[0], not(contains_substring("-")));
        expect_that!(keys[1], not(contains_substring("-")));
        expect_that!(keys[2], eq(&format!("{}-2", keys[0])));
        expect_that!(keys[3], eq(&format!("{}-2", keys[1])));
        expect_that!(keys[4], eq(&format!("{}-3", keys[0])));
    }

    #[gtest]
    fn an_indented_code_block_keeps_its_indent_in_every_line() {
        let source = "    code1\n    code2\n";

        let found = blocks(source);

        expect_that!(texts(source, &found), elements_are![eq(&"    code1\n    code2")]);
    }

    #[gtest]
    fn many_distinct_blocks_get_distinct_keys_quickly() {
        let source = (0..100_000).map(|n| n.to_string()).collect::<Vec<_>>().join("\n\n");

        let found = blocks(&source);

        let keys: std::collections::HashSet<&str> = found.iter().map(|block| block.key.as_str()).collect();
        expect_that!(found.len(), eq(100_000));
        expect_that!(keys.len(), eq(100_000));
    }

    #[gtest]
    fn a_paragraph_with_an_image_is_a_paragraph() {
        let source = "A paragraph with ![a](image:x) in it.\n\n- one\n- ![a](x.png)\n";

        let found = blocks(source);

        expect_that!(
            found.iter().map(|block| block.kind).collect::<Vec<_>>(),
            elements_are![eq(&BlockKind::Paragraph), eq(&BlockKind::List)]
        );
    }

    #[gtest]
    fn a_source_over_the_block_cap_is_refused() {
        let paragraphs = |count: usize| (0..count).map(|n| format!("word{n}")).collect::<Vec<_>>().join("\n\n");

        expect_that!(NewDocumentVersion::parse("T", &paragraphs(MAX_BLOCKS)), ok(anything()));
        expect_that!(
            NewDocumentVersion::parse("T", &paragraphs(MAX_BLOCKS + 1)),
            err(eq(&ValidationError::TooManyBlocks { max: MAX_BLOCKS }))
        );
    }

    #[gtest]
    fn a_source_over_a_megabyte_is_too_long() {
        let at_limit = "a".repeat(MAX_SOURCE_BYTES);
        let over = "a".repeat(MAX_SOURCE_BYTES + 1);

        expect_that!(NewDocumentVersion::parse("T", &at_limit), ok(anything()));
        expect_that!(
            NewDocumentVersion::parse("T", &over),
            err(eq(&ValidationError::TooManyBytes {
                field: Field::Source,
                max: MAX_SOURCE_BYTES
            }))
        );
    }

    #[gtest]
    fn a_source_without_blocks_is_empty() {
        let empty = ValidationError::Empty { field: Field::Source };

        expect_that!(split_blocks(" \n\t\n"), err(eq(&empty)));
        expect_that!(split_blocks("[ref]: https://example.test\n"), err(eq(&empty)));
    }

    #[gtest]
    fn a_version_keeps_its_source_as_sent_and_its_title_is_checked_first() {
        let version = NewDocumentVersion::parse("  A title ", "Text\r\n\r\n").expect("valid");

        expect_that!(version.title.as_str(), eq("A title"));
        expect_that!(version.source, eq("Text\r\n\r\n"));
        expect_that!(
            NewDocumentVersion::parse(" ", " "),
            err(eq(&ValidationError::Empty { field: Field::Title }))
        );
        expect_that!(
            NewDocumentVersion::parse("Title", " "),
            err(eq(&ValidationError::Empty { field: Field::Source }))
        );
    }

    #[gtest]
    fn the_first_number_is_one_and_the_next_follows_the_highest() {
        let number = |value| DocumentNumber::new(value).expect("positive");

        expect_that!(DocumentNumber::after([]), eq(DocumentNumber::FIRST));
        expect_that!(DocumentNumber::after([number(1), number(2)]).get(), eq(3));
        expect_that!(DocumentNumber::after([number(5), number(2)]).get(), eq(6));
        expect_that!(VersionNumber::after([]).get(), eq(1));
    }

    #[gtest]
    fn a_number_is_a_positive_integer_in_digits() {
        expect_that!(DocumentNumber::parse("12").map(DocumentNumber::get), some(eq(12)));
        expect_that!(DocumentNumber::parse("0"), none());
        expect_that!(DocumentNumber::parse("-1"), none());
        expect_that!(DocumentNumber::parse("abc"), none());
    }
}
