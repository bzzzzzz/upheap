//! The poll of Jira, run by the `jira` tick job after the push: each Jira comment on a synced issue that isn't linked
//! yet becomes a comment on its item, written as the sync's owner and marked as from Jira. An issue whose description
//! was edited in Jira since the sync wrote it puts its item in the outbox, and the push applies the edit
//! ([`crate::jira_push`]).
//!
//! For each link whose owner still has access, it searches the epic's child issues updated since the link's last
//! poll, reads the comments of each one the sync made an issue link for (and whose item is still in the link's heap),
//! and copies those with no comment link. Copying is idempotent, so the window only has to be wide enough: it is
//! given as a relative date (`-<N>m`), because an absolute date in a query is read in the Jira account's time zone,
//! which the server doesn't know, and it overlaps the last poll by five minutes.
//!
//! An issue whose comment has to wait (its item is held by another person's agent, or a copy failed) is flagged on its
//! issue link. Each poll of a link starts by reading the comments of the flagged issues whose items are in the link's
//! heap, and clears the flag once their comments are copied. So the link's poll time doesn't wait for them: it moves
//! to the start of this poll when the search and every issue it found were read, and when the poll stops early (out of
//! time, a Jira error) to the latest update time of the issues it got through, waiting ones included, or stays when
//! there is none (the search is oldest update first). Issues updated after a waiting one are worked off over several
//! ticks while the hold lasts, and the next window starts where this one got to. Many waiting issues can use a poll's
//! whole time; the search then waits for a later tick. Links are visited never tried first, then the longest since a
//! poll last started on them, whatever came of it (unless time ran out before it read any comments and it wasn't the
//! tick's first link): a poll that runs out of time doesn't starve the same links every tick.
//!
//! A refusal of the account, a rate limit, a network failure or a `5xx` ends the poll and is stored as the link's
//! last error. Any other `4xx` on a link's search is stored as its last error and the poll goes on to the next link;
//! one on an issue's comments is stored too, and the poll goes on to the next issue. An archived heap isn't polled. Like the
//! push, the poll doesn't clear an error: the push's end of pass does.

use std::time::Instant;

use domain::{ItemId, Timestamp};
use store::jira_links::{HeapLink, IssueLink};

use crate::Services;
use crate::auth::sha256_hex;
use crate::comments::CopyOutcome;
use crate::jira_push::{CALLS_END, ItemError, POLL_CALLS_FOR, Pass, PushError, jira_text, stops_the_pass};

/// How many minutes the poll's window reaches back past the last poll, so a change made while it ran is read again.
const OVERLAP_MINUTES: i64 = 5;
const MILLIS_PER_MINUTE: i64 = 60_000;

/// What one poll did, for the log.
#[derive(Default)]
struct PollSummary {
    /// Issues whose comments were read.
    issues_read: u32,
    /// Jira comments copied to items.
    comments_copied: u32,
}

impl Services {
    /// Copies the new Jira comments of every linked heap's issues onto their items, until 14 s after `started`, the
    /// start of the job. Does nothing when Jira isn't set up. Fails when the account is refused or Jira can't be
    /// reached, after storing the error on the link.
    pub(crate) async fn poll_jira(&self, started: Instant) -> Result<(), PushError> {
        let Some(settings) = &self.settings.jira else {
            return Ok(());
        };
        let pass = Pass::new(self, settings, started + POLL_CALLS_FOR, started + CALLS_END);
        let mut summary = PollSummary::default();
        let mut stopped = Ok(());
        let mut links = store::jira_links::list_all_heap_links(&self.db).await?;
        // Never tried first (oldest link first), then the longest since a poll started on it.
        links.sort_by_key(|link| {
            (
                link.poll_tried_at.is_some(),
                link.poll_tried_at.unwrap_or(link.created_at),
            )
        });
        // Whether no link was polled yet this tick.
        let mut first = true;
        for link in links {
            if !pass.owner_has_access(&link).await? {
                // The push says so on the link.
                continue;
            }
            // An archived heap takes no comments. Its poll time stays, so the window covers the archived time once
            // the heap is unarchived.
            if store::heaps::find_heap(&self.db, link.heap_id)
                .await?
                .is_none_or(|heap| heap.is_archived())
            {
                continue;
            }
            let polled = pass.poll_link(&link, first, &mut summary).await;
            first = false;
            match polled {
                Ok(()) => {}
                Err(ItemError::OutOfTime | ItemError::Cancelled) => break,
                Err(ItemError::Store(error)) => return Err(error.into()),
                Err(error) => {
                    let message = format!("{}: {error}", link.epic_key);
                    tracing::warn!(heap_id = %link.heap_id, %message, "can't poll Jira");
                    store::jira_links::record_link_error(&self.db, link.heap_id, &message).await?;
                    if let ItemError::Jira { error, .. } = error
                        && stops_the_pass(&error)
                    {
                        stopped = Err(PushError::Jira(error));
                        break;
                    }
                }
            }
        }
        tracing::info!(
            issues_read = summary.issues_read,
            comments_copied = summary.comments_copied,
            "jira poll finished"
        );
        stopped
    }
}

impl Pass<'_> {
    /// Reads the new comments of the link's heap, and moves the link's poll time as far as the issues it handled reach.
    /// `first` says it is the first link polled this tick.
    async fn poll_link(&self, link: &HeapLink, first: bool, summary: &mut PollSummary) -> Result<(), ItemError> {
        let db = &self.services.db;
        let client = &self.settings.client;
        let search_started = self.services.now();
        let minutes = window_minutes(link.polled_at, link.created_at, search_started);
        let jql = format!(
            "parent = {} AND updated >= \"-{minutes}m\" ORDER BY updated ASC",
            link.epic_id
        );
        let issues_read_before = summary.issues_read;
        // The latest update time of the issues the search got through.
        let mut upto: Option<Timestamp> = None;
        let result: Result<(), ItemError> = async {
            self.retry_waiting_issues(link, summary).await?;
            let mut found: Vec<jira::FoundIssue> = Vec::new();
            let mut token: Option<String> = None;
            loop {
                self.in_time()?;
                let page = self.read(client.search_issues(&jql, token.as_deref())).await?;
                found.extend(page.issues);
                token = page.next_page_token;
                if token.is_none() {
                    break;
                }
            }
            self.read_issues(link, found, summary, &mut upto).await
        }
        .await;
        // The link goes to the back of the next tick's order once its poll did something. One cut off by the time
        // before it read any comments keeps its place, or a link visited late in every tick would never get the time;
        // unless it came first and so had all the time there was, or a link too big for one tick would stay first.
        let cut_off = matches!(result, Err(ItemError::OutOfTime | ItemError::Cancelled));
        if first || !cut_off || summary.issues_read > issues_read_before {
            store::jira_links::record_link_poll_tried(db, link.heap_id, search_started).await?;
        }
        // The poll time moves as far as the issues the search got through reach, also when it stopped early, so the
        // next tick doesn't read them again. An issue whose comments wait is flagged and retried first by the next
        // polls, so it doesn't hold the time back.
        let to = if result.is_ok() {
            Some(search_started)
        } else {
            // Jira's own time: the overlap covers a small difference between its clock and the server's.
            upto.map(|upto| upto.min(search_started))
        };
        if let Some(to) = to
            && link.polled_at.is_none_or(|polled_at| to > polled_at)
        {
            store::jira_links::record_link_poll(db, link.heap_id, to).await?;
        }
        result
    }

    /// Reads the comments of the issues flagged as waiting whose items are in the link's heap, copying what is new,
    /// and clears the flag of each whose comments all copied.
    async fn retry_waiting_issues(&self, link: &HeapLink, summary: &mut PollSummary) -> Result<(), ItemError> {
        let db = &self.services.db;
        for (item_id, issue_link) in store::jira_links::list_waiting_issue_links(db, link.heap_id).await? {
            let outcome = self.read_issue(link, item_id, &issue_link, summary).await?;
            store::jira_links::set_comments_wait(db, item_id, outcome == IssueOutcome::Waiting).await?;
        }
        Ok(())
    }

    /// Reads the comments of the issues found, oldest update first, copying what is new, flags the issues whose
    /// comments wait, and moves `upto` to the latest update time of the issues it got through.
    async fn read_issues(
        &self,
        link: &HeapLink,
        found: Vec<jira::FoundIssue>,
        summary: &mut PollSummary,
        upto: &mut Option<Timestamp>,
    ) -> Result<(), ItemError> {
        let db = &self.services.db;
        for issue in found {
            let updated = issue.updated().and_then(parse_updated);
            if let Some((item_id, issue_link)) = store::jira_links::find_issue_link_by_issue_id(db, &issue.id).await?
                && store::items::find_item(db, item_id)
                    .await?
                    .is_some_and(|item| item.heap_id == link.heap_id)
            {
                // A description edited in Jira: the push applies the rule, which needs the item in the outbox.
                if issue_link
                    .jira_text_hash
                    .as_deref()
                    .is_some_and(|recorded| recorded != sha256_hex(&jira_text(issue.description())))
                {
                    store::jira_outbox::mark_items(
                        db,
                        &[item_id],
                        self.services.now(),
                        store::jira_outbox::Mark::Ordinary,
                    )
                    .await?;
                }
                let outcome = self.read_issue(link, item_id, &issue_link, summary).await?;
                store::jira_links::set_comments_wait(db, item_id, outcome == IssueOutcome::Waiting).await?;
            }
            *upto = (*upto).max(updated);
        }
        Ok(())
    }

    /// Reads the comments of the issue of `item_id` and copies those not copied yet. It is `Waiting` when a comment
    /// can't be copied yet (the item is held, or the copy failed), and `Handled` otherwise, also when Jira refuses
    /// the comments, which would come back every tick.
    async fn read_issue(
        &self,
        link: &HeapLink,
        item_id: ItemId,
        issue_link: &IssueLink,
        summary: &mut PollSummary,
    ) -> Result<IssueOutcome, ItemError> {
        let db = &self.services.db;
        self.in_time()?;
        let comments = match self
            .read(self.settings.client.list_comments(&issue_link.issue_id))
            .await
        {
            Ok(comments) => comments,
            Err(ItemError::Jira { error, .. }) if !stops_the_pass(&error) => {
                let message = format!("{}: can't read its Jira comments: {}", issue_link.issue_key, error);
                store::jira_links::record_link_error(db, link.heap_id, &message).await?;
                return Ok(IssueOutcome::Handled);
            }
            Err(error) => return Err(error),
        };
        summary.issues_read += 1;
        let ids: Vec<String> = comments.iter().map(|comment| comment.id.clone()).collect();
        let linked = store::jira_comments::list_linked_jira_comments(db, &ids).await?;
        let mut waiting = false;
        for comment in comments.iter().filter(|comment| !linked.contains(&comment.id)) {
            let skipped = match self
                .services
                .copy_jira_comment(link.linked_by, item_id, &issue_link.issue_key, comment)
                .await
            {
                Ok(CopyOutcome::Copied) => {
                    summary.comments_copied += 1;
                    None
                }
                Ok(CopyOutcome::Held) => {
                    waiting = true;
                    None
                }
                Ok(CopyOutcome::Full) => {
                    Some("the item has the most comments it can take; a Jira comment wasn't copied".to_owned())
                }
                Ok(CopyOutcome::Rejected(why)) => Some(format!("can't copy a Jira comment: {why}")),
                Err(crate::ServiceError::Store(error)) => return Err(error.into()),
                Err(error) => {
                    waiting = true;
                    Some(format!("can't copy a Jira comment: {error}"))
                }
            };
            // A comment that can never be copied is noted and counted as handled, so it doesn't stall the poll.
            if let Some(note) = skipped {
                let message = format!("{}: {note}", issue_link.issue_key);
                store::jira_links::record_link_error(db, link.heap_id, &message).await?;
            }
        }
        Ok(if waiting {
            IssueOutcome::Waiting
        } else {
            IssueOutcome::Handled
        })
    }
}

/// What reading one issue's comments came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IssueOutcome {
    /// Nothing is left to copy, or Jira won't give the comments.
    Handled,
    /// A comment is still to copy: its item is held, or a copy failed.
    Waiting,
}

/// Jira's `updated` (`2026-12-11T10:00:00.000+0000`) as a time.
fn parse_updated(text: &str) -> Option<Timestamp> {
    let parsed = jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%.f%z", text).ok()?;
    let at = parsed.to_timestamp().ok()?;
    Timestamp::from_millis(at.as_millisecond())
}

/// How many minutes back a poll that starts at `now` searches, when the last one started at `polled_at` (at
/// `created_at`, the link's creation, when it never ran): the whole minutes between them, rounded up, plus five.
/// Never fewer than five.
fn window_minutes(polled_at: Option<Timestamp>, created_at: Timestamp, now: Timestamp) -> i64 {
    let since = polled_at.unwrap_or(created_at);
    let elapsed = (now.as_millis() - since.as_millis()).max(0);
    (elapsed + MILLIS_PER_MINUTE - 1) / MILLIS_PER_MINUTE + OVERLAP_MINUTES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(millis: i64) -> Timestamp {
        Timestamp::from_millis(millis).expect("a time in range")
    }

    #[test]
    fn the_window_rounds_the_minutes_since_the_last_poll_up_and_adds_five() {
        let created = at(0);
        assert_eq!(window_minutes(Some(at(0)), created, at(0)), 5);
        assert_eq!(window_minutes(Some(at(0)), created, at(1)), 6);
        assert_eq!(window_minutes(Some(at(0)), created, at(60_000)), 6);
        assert_eq!(window_minutes(Some(at(0)), created, at(61_000)), 7);
        assert_eq!(window_minutes(Some(at(10 * 60_000)), created, at(13 * 60_000 + 1)), 9);
    }

    #[test]
    fn updated_times_are_read_as_jira_writes_them() {
        let expected = at(1_797_000_000_123);
        let text = jiff::Timestamp::from_millisecond(1_797_000_000_123)
            .expect("in range")
            .strftime("%Y-%m-%dT%H:%M:%S%.3f+0000")
            .to_string();
        assert_eq!(parse_updated(&text), Some(expected));
        assert_eq!(
            parse_updated("2026-12-11T12:00:00.000+0200"),
            parse_updated("2026-12-11T10:00:00.000+0000")
        );
        assert_eq!(parse_updated("yesterday"), None);
    }

    #[test]
    fn the_window_of_a_link_never_polled_starts_at_its_creation() {
        assert_eq!(window_minutes(None, at(1_000_000), at(1_000_000 + 125_000)), 8);
    }
}
