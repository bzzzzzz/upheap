//! The time a read may spend on diffs: history's page and a document's diff both make many word diffs, and one long
//! text with its words reordered can take seconds, so each diff gets a deadline and each read a budget, and the work runs
//! off the async workers.

use std::time::{Duration, Instant};

use domain::text_diff::{WordDiff, diff_words};

/// How long one word diff may take. Most take well under a millisecond; a long text with its words reordered can take
/// seconds, so past this the change shows both versions in full, as it does when too little stayed the same.
const DIFF_DEADLINE: Duration = Duration::from_millis(20);

/// How long the diffs of one read may take together: its word diffs, and for a document the matching of its blocks. Past it, the read's later changes show both versions in
/// full, so a read of many costly edits costs this, not a deadline per edit.
pub(crate) const READ_DIFF_BUDGET: Duration = Duration::from_millis(500);

/// The time left for a read's diffs.
pub(crate) struct DiffBudget {
    ends: Instant,
}

impl DiffBudget {
    pub(crate) fn start() -> Self {
        Self {
            ends: Instant::now() + READ_DIFF_BUDGET,
        }
    }

    /// When the read's diffs must have finished.
    pub(crate) const fn ends(&self) -> Instant {
        self.ends
    }

    /// The word diff from `before` to `after`, or `None` when [`diff_words`] gives none, the read's budget is spent, or
    /// the diff doesn't finish by its deadline: one cut short would mark text as changed that wasn't.
    pub(crate) fn diff(&self, before: &str, after: &str) -> Option<WordDiff> {
        let now = Instant::now();
        if now >= self.ends {
            return None;
        }
        let deadline = (now + DIFF_DEADLINE).min(self.ends);
        diff_words(before, after, Some(deadline)).filter(|_| Instant::now() < deadline)
    }
}

/// `work` on a blocking thread, since its diffs may take up to [`READ_DIFF_BUDGET`] of CPU.
pub(crate) async fn run_off_workers<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work)
        .await
        // The task fails only if `work` panics, which carries on as it would have inline, or if the runtime shuts down
        // before it starts, when `into_panic` panics in its place: the server is stopping either way.
        .unwrap_or_else(|err| std::panic::resume_unwind(err.into_panic()))
}

/// Texts whose word diff is costly, for tests.
#[cfg(test)]
pub(crate) mod costly {
    use std::time::Duration;

    /// How far past [`super::READ_DIFF_BUDGET`] a test lets a read of costly diffs run: the work around the budget takes a
    /// fraction of a second in a debug build, and the full diffs a test makes would take tens of seconds or more. 5 s
    /// tells those apart with room for a slow or loaded runner.
    pub(crate) const SLACK: Duration = Duration::from_secs(5);

    /// `count` one-letter words, from a fixed linear congruential sequence: they read as random, but every run is the
    /// same. 10,000 is the most a 20,000-character text holds.
    pub(crate) fn random_words(count: usize) -> Vec<String> {
        let mut state: u32 = 1;
        (0..count)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let letter = u8::try_from((state >> 16) % 26).unwrap_or(0);
                char::from(b'a' + letter).to_string()
            })
            .collect()
    }

    /// The words, and the same words with the last `reversed` of them in reverse order.
    pub(crate) fn reordered_pair(words: &[String], reversed: usize) -> (String, String) {
        let (kept, tail) = words.split_at(words.len() - reversed);
        let after: Vec<&str> = kept.iter().chain(tail.iter().rev()).map(String::as_str).collect();
        (words.join(" "), after.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::costly::{random_words, reordered_pair};
    use super::*;

    #[gtest]
    fn a_diff_that_misses_its_deadline_is_dropped() {
        // The unchanged opening keeps enough words for a diff, but the reordered rest takes longer than a diff may, so
        // the diff is cut short and would mark kept words as removed and added.
        let (before, after) = reordered_pair(&random_words(10_000), 4_000);

        expect_that!(DiffBudget::start().diff(&before, &after), none());
    }
}
