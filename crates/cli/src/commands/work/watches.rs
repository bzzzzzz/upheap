//! What a watched pull request got since its watch began: reads the pull request's JSON, in the shape `gh pr view
//! --json state,mergeable,comments,reviews,statusCheckRollup` prints with each author's `__typename` added, and says
//! what came, one markdown line each.
//!
//! Only text from the repository's own people and bots counts: a public pull request takes comments from anyone, and
//! what a watch fires is saved as the person's own comment, so an outsider's text must not wake the agent or read as
//! the person's word. A comment or review counts when GitHub reports its author's association as `OWNER`, `MEMBER` or
//! `COLLABORATOR`, or its author is a `Bot`; a comment also counts when the person wrote it. A bot is a GitHub App,
//! which can write only to a repository whose owner installed it, so its text is the repository's own; GitHub gives
//! it `CONTRIBUTOR` or `NONE`, which is why its type is asked. Its line says it is a bot, since a workflow can repeat
//! an outsider's words. Everything else is dropped without a trace, not even counted, since a count would invite the
//! run to go read it.
//!
//! Pure: no `gh`, no clock. The loop (`run.rs`) runs `gh` (`SystemPullRequests`) and sends what this says to the
//! server.

use serde::Deserialize;

/// Why what `gh` printed couldn't be read.
#[derive(Debug, thiserror::Error)]
pub(super) enum ReadError {
    #[error("gh printed something that isn't the pull request's JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("gh printed a time that can't be read: {value:?}")]
    Time {
        value: String,
        #[source]
        source: jiff::Error,
    },
}

/// The fields of the pull request the loop uses. GitHub leaves out or nulls what a pull request hasn't got, so every
/// field is optional.
#[derive(Debug, Default, Deserialize)]
struct PullRequest {
    state: Option<String>,
    /// `MERGEABLE`, `CONFLICTING`, or `UNKNOWN` while GitHub works it out after a push.
    mergeable: Option<String>,
    #[serde(default)]
    comments: Vec<Comment>,
    #[serde(default)]
    reviews: Vec<Review>,
    #[serde(default, rename = "statusCheckRollup")]
    checks: Vec<Check>,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: Option<String>,
    /// `User`, `Bot`, `Organization`, `Mannequin` or `EnterpriseUserAccount`, as GitHub's GraphQL API says.
    #[serde(rename = "__typename")]
    kind: Option<String>,
}

impl Author {
    fn is_bot(&self) -> bool {
        self.kind.as_deref() == Some("Bot")
    }
}

#[derive(Debug, Deserialize)]
struct Comment {
    author: Option<Author>,
    #[serde(rename = "createdAt")]
    created_at: Option<String>,
    url: Option<String>,
    /// `OWNER`, `MEMBER`, `COLLABORATOR`, `CONTRIBUTOR`, `NONE` and others, as GitHub says.
    #[serde(rename = "authorAssociation")]
    association: Option<String>,
    /// Whether the person `gh` is signed in as wrote it.
    #[serde(default, rename = "viewerDidAuthor")]
    by_viewer: bool,
}

#[derive(Debug, Deserialize)]
struct Review {
    author: Option<Author>,
    /// `null` while the review is pending.
    #[serde(rename = "submittedAt")]
    submitted_at: Option<String>,
    state: Option<String>,
    #[serde(rename = "authorAssociation")]
    association: Option<String>,
}

/// A check run or a status context, told apart by `__typename`.
#[derive(Debug, Deserialize)]
struct Check {
    #[serde(rename = "__typename")]
    kind: Option<String>,
    name: Option<String>,
    conclusion: Option<String>,
    #[serde(rename = "completedAt")]
    completed_at: Option<String>,
    #[serde(rename = "detailsUrl")]
    details_url: Option<String>,
    context: Option<String>,
    state: Option<String>,
    #[serde(rename = "startedAt")]
    started_at: Option<String>,
    #[serde(rename = "targetUrl")]
    target_url: Option<String>,
}

/// A time `gh` printed, in UTC milliseconds, or `None` when it printed none.
fn millis(text: Option<&str>) -> Result<Option<i64>, ReadError> {
    text.map(|value| {
        value
            .parse::<jiff::Timestamp>()
            .map(jiff::Timestamp::as_millisecond)
            .map_err(|source| ReadError::Time {
                value: value.to_owned(),
                source,
            })
    })
    .transpose()
}

/// Whether the time `gh` printed is after `since`, in UTC milliseconds.
fn after(text: Option<&str>, since: i64) -> Result<bool, ReadError> {
    Ok(millis(text)?.is_some_and(|at| at > since))
}

/// Whether an association `gh` printed is one of the repository's own people: its owner, a member of the
/// organisation that owns it, or a collaborator. Not quite write access (a collaborator may only read), but never an
/// outsider.
fn is_insider(association: Option<&str>) -> bool {
    matches!(association, Some("OWNER" | "MEMBER" | "COLLABORATOR"))
}

fn is_bot(author: Option<&Author>) -> bool {
    author.is_some_and(Author::is_bot)
}

fn login(author: Option<&Author>) -> &str {
    author.and_then(|author| author.login.as_deref()).unwrap_or("ghost")
}

/// Who the author is, as a line says it: `bot` for a bot, else its association, lowercase, or `unknown` when GitHub
/// gave none.
fn who(author: Option<&Author>, association: Option<&str>) -> String {
    if is_bot(author) {
        return "bot".to_owned();
    }
    association.map_or_else(|| "unknown".to_owned(), str::to_ascii_lowercase)
}

/// What came to the pull request that `json` describes since `since` (UTC milliseconds), as markdown lines in this
/// order: merged or closed, or a merge conflict on an open one, then new comments, new reviews and failed checks.
/// Merged, closed and a conflict are states, not events: they count whenever `since` is. Comments and reviews count
/// only from the repository's owner, members, collaborators and bots, and the person's own comments; each line says it
/// is on the pull request and names the author and their association, or that it is a bot. `None` when nothing came.
/// When the lines would pass `limit` characters, the lines that fit, then `- And <n> more.`
pub(super) fn what_came(json: &str, since: i64, limit: usize) -> Result<Option<String>, ReadError> {
    let pull: PullRequest = serde_json::from_str(json)?;
    let mut lines: Vec<String> = Vec::new();
    match pull.state.as_deref() {
        Some("MERGED") => lines.push("- Merged.".to_owned()),
        Some("CLOSED") => lines.push("- Closed without merging.".to_owned()),
        // Behind the base branch isn't a conflict: it can still be merged, and every merge to the base would fire it.
        _ if pull.mergeable.as_deref() == Some("CONFLICTING") => {
            lines.push("- Merge conflicts with the base branch.".to_owned());
        }
        _ => {}
    }
    for comment in &pull.comments {
        let author = comment.author.as_ref();
        if (comment.by_viewer || is_insider(comment.association.as_deref()) || is_bot(author))
            && after(comment.created_at.as_deref(), since)?
        {
            lines.push(format!(
                "- A comment on the pull request by @{} ({}): {}",
                login(author),
                who(author, comment.association.as_deref()),
                comment.url.as_deref().unwrap_or_default()
            ));
        }
    }
    for review in &pull.reviews {
        let how = match review.state.as_deref() {
            Some("APPROVED") => "approved",
            Some("CHANGES_REQUESTED") => "changes requested",
            Some("COMMENTED") => "commented",
            Some("DISMISSED") => "dismissed",
            _ => continue,
        };
        let author = review.author.as_ref();
        if (is_insider(review.association.as_deref()) || is_bot(author))
            && after(review.submitted_at.as_deref(), since)?
        {
            // A review comes with no address: the pull request's own is the pointer.
            lines.push(format!(
                "- A review on the pull request by @{} ({}, {how})",
                login(author),
                who(author, review.association.as_deref()),
            ));
        }
    }
    for check in &pull.checks {
        match check.kind.as_deref() {
            Some("CheckRun")
                if matches!(
                    check.conclusion.as_deref(),
                    Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED")
                ) && after(check.completed_at.as_deref(), since)? =>
            {
                lines.push(format!(
                    "- Check {} failed: {}",
                    check.name.as_deref().unwrap_or_default(),
                    check.details_url.as_deref().unwrap_or_default()
                ));
            }
            Some("StatusContext")
                if matches!(check.state.as_deref(), Some("FAILURE" | "ERROR"))
                    && after(check.started_at.as_deref(), since)? =>
            {
                lines.push(format!(
                    "- Check {} failed: {}",
                    check.context.as_deref().unwrap_or_default(),
                    check.target_url.as_deref().unwrap_or_default()
                ));
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        return Ok(None);
    }
    Ok(Some(cut(&lines, limit)))
}

/// `lines` joined, or when that passes `limit` characters, the first lines that leave room for `- And <n> more.`
fn cut(lines: &[String], limit: usize) -> String {
    let whole = lines.join("\n");
    if whole.chars().count() <= limit {
        return whole;
    }
    let mut kept = lines.len();
    loop {
        kept -= 1;
        let mut text = lines[..kept].join("\n");
        if kept > 0 {
            text.push('\n');
        }
        text.push_str(&format!("- And {} more.", lines.len() - kept));
        if kept == 0 || text.chars().count() <= limit {
            return text;
        }
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    /// 2026-01-10T10:00:00Z.
    const SINCE: i64 = 1_768_039_200_000;
    const LIMIT: usize = 10_000;

    fn came(json: &str) -> Option<String> {
        what_came(json, SINCE, LIMIT).expect("readable")
    }

    #[gtest]
    fn a_merged_pull_request_says_so_whenever_it_happened() {
        expect_that!(came(r#"{"state":"MERGED"}"#), some(eq("- Merged.")));
    }

    #[gtest]
    fn a_closed_pull_request_says_so() {
        expect_that!(came(r#"{"state":"CLOSED"}"#), some(eq("- Closed without merging.")));
    }

    #[gtest]
    fn a_conflict_says_so_whenever_it_began() {
        expect_that!(
            came(r#"{"state":"OPEN","mergeable":"CONFLICTING"}"#),
            some(eq("- Merge conflicts with the base branch."))
        );
    }

    #[gtest]
    fn a_conflict_comes_before_what_else_came() {
        let json = r#"{"state":"OPEN","mergeable":"CONFLICTING","comments":[
            {"author":{"login":"bot"},"authorAssociation":"MEMBER","createdAt":"2026-01-10T10:00:01Z","url":"https://x/c"}]}"#;
        expect_that!(
            came(json),
            some(eq(
                "- Merge conflicts with the base branch.\n- A comment on the pull request by @bot (member): https://x/c"
            ))
        );
    }

    #[gtest]
    fn mergeable_or_unknown_is_no_news() {
        expect_that!(came(r#"{"state":"OPEN","mergeable":"MERGEABLE"}"#), none());
        expect_that!(came(r#"{"state":"OPEN","mergeable":"UNKNOWN"}"#), none());
    }

    #[gtest]
    fn a_closed_pull_request_with_a_conflict_says_only_that_it_closed() {
        expect_that!(
            came(r#"{"state":"CLOSED","mergeable":"CONFLICTING"}"#),
            some(eq("- Closed without merging."))
        );
    }

    #[gtest]
    fn only_a_comment_after_since_counts() {
        let json = r#"{"state":"OPEN","comments":[
            {"author":{"login":"old"},"authorAssociation":"MEMBER","createdAt":"2026-01-10T09:59:59Z","url":"https://x/c1"},
            {"author":{"login":"bot"},"authorAssociation":"MEMBER","createdAt":"2026-01-10T10:00:01Z","url":"https://x/c2"}]}"#;
        expect_that!(
            came(json),
            some(eq("- A comment on the pull request by @bot (member): https://x/c2"))
        );
    }

    #[gtest]
    fn a_submitted_review_counts_and_a_pending_one_does_not() {
        let json = r#"{"state":"OPEN","reviews":[
            {"author":{"login":"ann"},"authorAssociation":"MEMBER","submittedAt":"2026-01-10T11:00:00Z","state":"CHANGES_REQUESTED"},
            {"author":{"login":"bob"},"authorAssociation":"MEMBER","submittedAt":null,"state":"PENDING"},
            {"author":{"login":"cy"},"authorAssociation":"MEMBER","submittedAt":"2026-01-10T11:05:00Z","state":"APPROVED"}]}"#;
        expect_that!(
            came(json),
            some(eq(
                "- A review on the pull request by @ann (member, changes requested)\n- A review on the pull request by @cy (member, approved)"
            ))
        );
    }

    #[gtest]
    fn a_check_run_counts_only_when_it_failed_after_since() {
        let json = r#"{"state":"OPEN","statusCheckRollup":[
            {"__typename":"CheckRun","name":"build","conclusion":"FAILURE","completedAt":"2026-01-10T10:30:00Z","detailsUrl":"https://x/b"},
            {"__typename":"CheckRun","name":"lint","conclusion":"SUCCESS","completedAt":"2026-01-10T10:30:00Z","detailsUrl":"https://x/l"},
            {"__typename":"CheckRun","name":"e2e","conclusion":"CANCELLED","completedAt":"2026-01-10T10:30:00Z","detailsUrl":"https://x/e"},
            {"__typename":"CheckRun","name":"old","conclusion":"TIMED_OUT","completedAt":"2026-01-10T09:00:00Z","detailsUrl":"https://x/o"},
            {"__typename":"CheckRun","name":"slow","conclusion":null,"completedAt":null,"detailsUrl":"https://x/s"}]}"#;
        expect_that!(came(json), some(eq("- Check build failed: https://x/b")));
    }

    #[gtest]
    fn a_failing_status_context_counts() {
        let json = r#"{"state":"OPEN","statusCheckRollup":[
            {"__typename":"StatusContext","context":"ci/legacy","state":"ERROR","startedAt":"2026-01-10T10:30:00Z","targetUrl":"https://x/t"},
            {"__typename":"StatusContext","context":"ci/fine","state":"SUCCESS","startedAt":"2026-01-10T10:30:00Z","targetUrl":"https://x/u"}]}"#;
        expect_that!(came(json), some(eq("- Check ci/legacy failed: https://x/t")));
    }

    #[gtest]
    fn nothing_new_is_none() {
        let json = r#"{"state":"OPEN","comments":[{"author":{"login":"old"},"authorAssociation":"MEMBER","createdAt":"2026-01-01T00:00:00Z","url":"u"}],
            "reviews":[],"statusCheckRollup":[]}"#;
        expect_that!(came(json), none());
    }

    #[gtest]
    fn the_lines_come_in_order_and_are_cut_with_a_count_of_the_rest() {
        let json = r#"{"state":"MERGED","comments":[
            {"author":{"login":"a"},"authorAssociation":"MEMBER","createdAt":"2026-01-10T10:30:00Z","url":"u1"},
            {"author":{"login":"b"},"authorAssociation":"MEMBER","createdAt":"2026-01-10T10:31:00Z","url":"u2"},
            {"author":{"login":"c"},"authorAssociation":"MEMBER","createdAt":"2026-01-10T10:32:00Z","url":"u3"}]}"#;
        let whole = what_came(json, SINCE, LIMIT).expect("readable");
        expect_that!(
            whole,
            some(eq(
                "- Merged.\n- A comment on the pull request by @a (member): u1\n- A comment on the pull request by @b (member): u2\n- A comment on the pull request by @c (member): u3"
            ))
        );
        // Room for two lines and the count.
        let cut = what_came(json, SINCE, 100).expect("readable");
        expect_that!(
            cut,
            some(eq(
                "- Merged.\n- A comment on the pull request by @a (member): u1\n- And 2 more."
            ))
        );
    }

    #[gtest]
    fn what_isnt_json_is_an_error() {
        expect_that!(what_came("not json", SINCE, LIMIT), err(anything()));
    }

    #[gtest]
    fn a_comment_counts_only_from_an_insider_or_the_person() {
        let from = |extra: &str| {
            format!(
                r#"{{"state":"OPEN","comments":[{{"author":{{"login":"x"}},{extra}"createdAt":"2026-01-10T10:00:01Z","url":"https://x/c"}}]}}"#
            )
        };
        expect_that!(came(&from(r#""authorAssociation":"NONE","#)), none());
        expect_that!(came(&from("")), none());
        expect_that!(
            came(&from(r#""authorAssociation":"COLLABORATOR","#)),
            some(eq("- A comment on the pull request by @x (collaborator): https://x/c"))
        );
        expect_that!(
            came(&from(r#""authorAssociation":"CONTRIBUTOR","viewerDidAuthor":true,"#)),
            some(eq("- A comment on the pull request by @x (contributor): https://x/c"))
        );
        expect_that!(
            came(&from(r#""viewerDidAuthor":true,"#)),
            some(eq("- A comment on the pull request by @x (unknown): https://x/c"))
        );
    }

    #[gtest]
    fn a_review_counts_only_from_an_insider() {
        let from = |association: &str| {
            format!(
                r#"{{"state":"OPEN","reviews":[{{"author":{{"login":"x"}},"authorAssociation":"{association}","submittedAt":"2026-01-10T11:00:00Z","state":"APPROVED"}}]}}"#
            )
        };
        expect_that!(came(&from("NONE")), none());
        expect_that!(came(&from("CONTRIBUTOR")), none());
        expect_that!(
            came(&from("MEMBER")),
            some(eq("- A review on the pull request by @x (member, approved)"))
        );
    }

    #[gtest]
    fn a_bot_comment_counts_whatever_its_association_and_says_bot() {
        let from = |kind: &str| {
            format!(
                r#"{{"state":"OPEN","comments":[{{"author":{{"__typename":"{kind}","login":"github-actions"}},"authorAssociation":"NONE","createdAt":"2026-01-10T10:00:01Z","url":"https://x/c"}}]}}"#
            )
        };
        expect_that!(
            came(&from("Bot")),
            some(eq(
                "- A comment on the pull request by @github-actions (bot): https://x/c"
            ))
        );
        expect_that!(came(&from("User")), none());
    }

    #[gtest]
    fn a_bot_review_counts_whatever_its_association_and_says_bot() {
        let from = |kind: &str| {
            format!(
                r#"{{"state":"OPEN","reviews":[{{"author":{{"__typename":"{kind}","login":"copilot-pull-request-reviewer"}},"authorAssociation":"CONTRIBUTOR","submittedAt":"2026-01-10T11:00:00Z","state":"COMMENTED"}}]}}"#
            )
        };
        expect_that!(
            came(&from("Bot")),
            some(eq(
                "- A review on the pull request by @copilot-pull-request-reviewer (bot, commented)"
            ))
        );
        expect_that!(came(&from("User")), none());
    }

    #[gtest]
    fn an_old_bot_comment_does_not_count() {
        let json = r#"{"state":"OPEN","comments":[
            {"author":{"__typename":"Bot","login":"ci"},"authorAssociation":"NONE","createdAt":"2026-01-10T09:59:59Z","url":"https://x/c"}]}"#;
        expect_that!(came(json), none());
    }

    #[gtest]
    fn an_outsider_comment_beside_a_merge_says_only_merged() {
        let json = r#"{"state":"MERGED","comments":[
            {"author":{"login":"x"},"authorAssociation":"NONE","createdAt":"2026-01-10T10:00:01Z","url":"https://x/c"}]}"#;
        expect_that!(came(json), some(eq("- Merged.")));
    }
}
