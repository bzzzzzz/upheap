//! A block-by-block diff between two versions of a document, with a word diff inside a changed text block.
//!
//! Blocks are matched by the hash in their key: it is a hash of the block's text, so an equal hash is an unchanged
//! block. The `-2`, `-3` of a repeat is left out, since it moves when a copy is added or removed earlier. Between two
//! matched blocks, the removed and the added ones are paired in order as changed blocks.

use std::time::Instant;

use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

use crate::document::{BlockKey, BlockKind};
use crate::text::Context;
use crate::text_diff::WordDiff;

/// The longest text, in characters, a word diff is made of: a version may be 1 MB, so the diff is made per block and
/// only for blocks within this. A block this long with its words reordered can still take about a second to diff (see
/// `diff_words`), so the caller's `word_diff` bounds the time.
const MAX_WORD_DIFF_CHARS: usize = Context::MAX_CHARS;

/// What happened to a block between the two versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockChange {
    Same,
    Added,
    Removed,
    Changed,
}

/// A block of one version: its key, kind and text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockSide {
    pub key: BlockKey,
    pub kind: BlockKind,
    pub text: String,
}

/// A block of the diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffBlock {
    pub change: BlockChange,
    /// The new version's block, or the old version's for a removed one.
    pub block: BlockSide,
    /// The old version's block. Only for a changed one.
    pub old: Option<BlockSide>,
    /// The word diff of a changed block whose two sides are text and short enough, when enough of it stayed the same.
    pub words: Option<WordDiff>,
}

/// The blocks of the new version in reading order, each with what happened to it, and the removed ones where they
/// were. In a gap between matched blocks the changed pairs come first, then the removed ones left over, then the added.
///
/// `word_diff` makes the word diff of a changed text block's old and new text, or gives `None` to show both in full.
///
/// Versions are capped in blocks when published, but older ones may have far more, and the diff of their keys is
/// quadratic: it takes minutes when the two versions share few of them. So it stops at `deadline` when there is one:
/// past it, the rest of the two versions is matched coarsely, as removed and added blocks paired as changed, which is
/// still a true account of the change. A changed text block's word diff costs what `word_diff` lets it, up to what
/// [`MAX_WORD_DIFF_CHARS`] gives.
pub fn diff_blocks(
    old: &[BlockSide],
    new: &[BlockSide],
    deadline: Option<Instant>,
    word_diff: impl Fn(&str, &str) -> Option<WordDiff>,
) -> Vec<DiffBlock> {
    let old_keys: Vec<&str> = old.iter().map(|block| block.key.text_hash()).collect();
    let new_keys: Vec<&str> = new.iter().map(|block| block.key.text_hash()).collect();
    let mut blocks = Vec::with_capacity(new.len());
    // The gap being collected: unmatched old and new blocks since the last matched one.
    let mut removed: Vec<&BlockSide> = Vec::new();
    let mut added: Vec<&BlockSide> = Vec::new();
    for op in capture_diff_slices_deadline(Algorithm::Myers, &old_keys, &new_keys, deadline) {
        let (tag, old_range, new_range) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            flush_gap(&mut blocks, &mut removed, &mut added, &word_diff);
            blocks.extend(new[new_range].iter().map(|block| DiffBlock {
                change: BlockChange::Same,
                block: block.clone(),
                old: None,
                words: None,
            }));
        } else {
            removed.extend(&old[old_range]);
            added.extend(&new[new_range]);
        }
    }
    flush_gap(&mut blocks, &mut removed, &mut added, &word_diff);
    blocks
}

fn flush_gap(
    blocks: &mut Vec<DiffBlock>,
    removed: &mut Vec<&BlockSide>,
    added: &mut Vec<&BlockSide>,
    word_diff: &impl Fn(&str, &str) -> Option<WordDiff>,
) {
    let paired = removed.len().min(added.len());
    for (old, new) in removed.iter().zip(added.iter()) {
        blocks.push(DiffBlock {
            change: BlockChange::Changed,
            block: (*new).clone(),
            old: Some((*old).clone()),
            words: words_of(old, new, word_diff),
        });
    }
    for old in removed.iter().skip(paired) {
        blocks.push(DiffBlock {
            change: BlockChange::Removed,
            block: (*old).clone(),
            old: None,
            words: None,
        });
    }
    for new in added.iter().skip(paired) {
        blocks.push(DiffBlock {
            change: BlockChange::Added,
            block: (*new).clone(),
            old: None,
            words: None,
        });
    }
    removed.clear();
    added.clear();
}

fn words_of(old: &BlockSide, new: &BlockSide, word_diff: &impl Fn(&str, &str) -> Option<WordDiff>) -> Option<WordDiff> {
    let is_text = |side: &BlockSide| {
        !matches!(side.kind, BlockKind::Mermaid | BlockKind::Chart | BlockKind::Frame)
            && side.text.chars().count() <= MAX_WORD_DIFF_CHARS
    };
    if is_text(old) && is_text(new) {
        word_diff(&old.text, &new.text)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::BlockChange::{Added, Changed, Removed, Same};
    use std::time::Duration;

    use super::*;
    use crate::text_diff::diff_words;

    /// [`super::diff_blocks`] with word diffs that have no deadline.
    fn diff_blocks(old: &[BlockSide], new: &[BlockSide]) -> Vec<DiffBlock> {
        super::diff_blocks(old, new, None, |old, new| diff_words(old, new, None))
    }

    fn side(key: &str, kind: BlockKind, text: &str) -> BlockSide {
        BlockSide {
            key: BlockKey::new(key.to_owned()),
            kind,
            text: text.to_owned(),
        }
    }

    fn para(key: &str, text: &str) -> BlockSide {
        side(key, BlockKind::Paragraph, text)
    }

    fn changes(blocks: &[DiffBlock]) -> Vec<BlockChange> {
        blocks.iter().map(|block| block.change).collect()
    }

    #[gtest]
    fn equal_versions_are_all_same() {
        let blocks = [para("a", "One."), para("b", "Two.")];

        let diff = diff_blocks(&blocks, &blocks);

        expect_that!(changes(&diff), elements_are![eq(&Same), eq(&Same)]);
        expect_that!(diff[1].block.text, eq("Two."));
    }

    #[gtest]
    fn repeated_blocks_stay_the_same_when_a_copy_is_added_before_them() {
        let rule = |key: &str| side(key, BlockKind::Rule, "---");
        let old = [
            para("h", "Plan"),
            para("p1", "One."),
            rule("r"),
            para("p2", "Two."),
            rule("r-2"),
        ];
        let new = [
            para("h", "Plan"),
            para("p0", "Zero."),
            rule("r"),
            para("p1", "One."),
            rule("r-2"),
            para("p2", "Two."),
            rule("r-3"),
        ];

        let diff = diff_blocks(&old, &new);

        expect_that!(
            changes(&diff),
            elements_are![
                eq(&Same),
                eq(&Added),
                eq(&Added),
                eq(&Same),
                eq(&Same),
                eq(&Same),
                eq(&Same)
            ]
        );
        expect_that!(diff[6].block.key.as_str(), eq("r-3"));
    }

    #[gtest]
    fn a_block_added_in_the_middle_is_one_added_in_place() {
        let old = [para("a", "One."), para("c", "Three.")];
        let new = [para("a", "One."), para("b", "Two."), para("c", "Three.")];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Same), eq(&Added), eq(&Same)]);
        expect_that!(diff[1].block.key.as_str(), eq("b"));
        expect_that!(diff[1].old, none());
    }

    #[gtest]
    fn a_block_removed_is_one_removed_in_place() {
        let old = [para("a", "One."), para("b", "Two."), para("c", "Three.")];
        let new = [para("a", "One."), para("c", "Three.")];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Same), eq(&Removed), eq(&Same)]);
        expect_that!(diff[1].block.text, eq("Two."));
    }

    #[gtest]
    fn an_edited_paragraph_is_changed_with_both_sides_and_a_word_diff() {
        let old = [para("a", "One."), para("b", "Ship the web app on Friday")];
        let new = [para("a", "One."), para("b2", "Ship the web app on Monday")];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Same), eq(&Changed)]);
        expect_that!(diff[1].block.key.as_str(), eq("b2"));
        expect_that!(
            diff[1].old.as_ref().map(|old| old.text.as_str()),
            some(eq("Ship the web app on Friday"))
        );
        expect_that!(diff[1].words, some(anything()));
    }

    #[gtest]
    fn a_gap_of_one_removed_and_three_added_is_one_changed_then_two_added() {
        let old = [para("a", "One."), para("x", "Old text here now")];
        let new = [
            para("a", "One."),
            para("y1", "Old text here today"),
            para("y2", "New."),
            para("y3", "Newer."),
        ];

        let diff = diff_blocks(&old, &new);

        expect_that!(
            changes(&diff),
            elements_are![eq(&Same), eq(&Changed), eq(&Added), eq(&Added)]
        );
        expect_that!(diff[2].block.key.as_str(), eq("y2"));
        expect_that!(diff[3].block.key.as_str(), eq("y3"));
    }

    #[gtest]
    fn leftover_removed_blocks_come_after_the_changed_pairs() {
        let old = [para("x1", "Alpha beta gamma delta"), para("x2", "Gone.")];
        let new = [para("y1", "Alpha beta gamma epsilon")];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Changed), eq(&Removed)]);
        expect_that!(diff[1].block.key.as_str(), eq("x2"));
    }

    #[gtest]
    fn a_pair_with_a_mermaid_chart_or_frame_side_has_no_word_diff() {
        for kind in [BlockKind::Mermaid, BlockKind::Chart, BlockKind::Frame] {
            let old = [side("a", kind, "graph TD; A-->B and more words")];
            let new = [side("b", kind, "graph TD; A-->C and more words")];

            let diff = diff_blocks(&old, &new);

            expect_that!(changes(&diff), elements_are![eq(&Changed)]);
            expect_that!(diff[0].words, none());
            expect_that!(diff[0].old, some(anything()));
        }
    }

    #[gtest]
    fn a_paragraph_that_became_a_mermaid_block_has_no_word_diff() {
        let old = [para("a", "graph TD; A-->B and more words")];
        let new = [side("b", BlockKind::Mermaid, "graph TD; A-->C and more words")];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Changed)]);
        expect_that!(diff[0].words, none());
    }

    #[gtest]
    fn a_text_side_over_the_limit_has_no_word_diff() {
        let long = format!("{} end", "word ".repeat(MAX_WORD_DIFF_CHARS / 5));
        let old = [para("a", &long)];
        let new = [para("b", &format!("{long} more"))];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Changed)]);
        expect_that!(diff[0].words, none());
        expect_that!(diff[0].block.text.len(), gt(MAX_WORD_DIFF_CHARS));
    }

    #[gtest]
    fn past_the_deadline_the_middle_is_paired_coarsely_and_the_ends_still_match() {
        // In full, the middle's "s" would match; past the deadline only the shared opening and ending do.
        let old = [
            para("a", "One."),
            para("m1", "Old."),
            para("s", "Kept."),
            para("m2", "Gone."),
            para("z", "End."),
        ];
        let new = [
            para("a", "One."),
            para("n1", "New."),
            para("s", "Kept."),
            para("n2", "Here."),
            para("z", "End."),
        ];

        let diff = super::diff_blocks(&old, &new, Some(Instant::now()), |_, _| None);

        expect_that!(
            changes(&diff),
            elements_are![eq(&Same), eq(&Changed), eq(&Changed), eq(&Changed), eq(&Same)]
        );
        let keys: Vec<_> = diff.iter().map(|block| block.block.key.to_string()).collect();
        expect_that!(keys, elements_are![eq("a"), eq("n1"), eq("s"), eq("n2"), eq("z")]);
        let olds: Vec<_> = diff
            .iter()
            .filter_map(|block| block.old.as_ref().map(|old| old.key.to_string()))
            .collect();
        expect_that!(olds, elements_are![eq("m1"), eq("s"), eq("m2")]);
    }

    #[gtest]
    fn a_rewrite_that_keeps_too_little_is_changed_without_a_word_diff() {
        let old = [para("a", "The quick brown fox jumps")];
        let new = [para("b", "Entirely different sentence appears")];

        let diff = diff_blocks(&old, &new);

        expect_that!(changes(&diff), elements_are![eq(&Changed)]);
        expect_that!(diff[0].words, none());
    }

    fn distinct(prefix: &str, count: usize) -> Vec<BlockSide> {
        (0..count)
            .map(|n| para(&format!("{prefix}{n}"), &format!("{prefix} paragraph {n}")))
            .collect()
    }

    #[gtest]
    fn a_diff_of_two_disjoint_versions_at_the_cap_ends_in_time() {
        let started = Instant::now();

        // No deadline: at the cap the diff is cheap on its own.
        let diff = diff_blocks(&distinct("o", 2_000), &distinct("n", 2_000));

        // It takes about a second in a debug build, and a few on a busy machine. What this guards against is a diff
        // that takes minutes, so the limit leaves wide room for a slow or loaded runner and still tells the two apart.
        expect_that!(started.elapsed(), lt(Duration::from_secs(30)));
        expect_that!(diff.len(), eq(2_000));
        expect_that!(diff.iter().all(|block| block.change == Changed), eq(true));
    }

    #[gtest]
    fn a_diff_of_two_older_versions_above_the_cap_stops_at_its_deadline() {
        let started = Instant::now();

        let diff = super::diff_blocks(
            &distinct("o", 50_000),
            &distinct("n", 50_000),
            Some(started + Duration::from_millis(100)),
            |_, _| None,
        );

        // Well under a second in a debug build. Without its deadline this diff would take hours, so the limit only has
        // to tell those apart, with room for a slow or loaded runner.
        expect_that!(started.elapsed(), lt(Duration::from_secs(30)));
        expect_that!(diff.len(), eq(50_000));
    }
}
