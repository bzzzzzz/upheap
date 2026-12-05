//! The Agents page's history of the runs that ended as reached (`GET /me/results`).

use domain::run::RunReached;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::turns::GoalDto;
use crate::waiting::{ItemHeapDto, WaitingItemDto};

/// What a run reached when it ended as reached. More can join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = RunReached)]
pub enum RunReachedDto {
    /// The item is a note with context.
    WithContext,
    /// The item is a defined task.
    Defined,
    /// The note became other items or heaps, or a step.
    Became,
    /// A state this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<RunReached> for RunReachedDto {
    fn from(reached: RunReached) -> Self {
        match reached {
            RunReached::WithContext => Self::WithContext,
            RunReached::Defined => Self::Defined,
            RunReached::Became => Self::Became,
        }
    }
}

/// The page of the history to read.
#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ResultsQuery {
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
}

/// A page of the history: the runs that ended as reached in the last 30 days, newest first.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Results)]
pub struct ResultsDto {
    /// Up to 50 rows.
    pub rows: Vec<ResultRowDto>,
    /// Where the next page starts; `null` when there are no more runs in the last 30 days.
    pub next_cursor: Option<String>,
}

/// One run that ended as reached.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ResultRow)]
pub struct ResultRowDto {
    pub run_id: Uuid,
    /// UTC milliseconds: when the run ended.
    pub ended_at: i64,
    /// The local calendar date the run ended on in the client's time zone, `YYYY-MM-DD`: the key rows are grouped by.
    #[schema(example = "2026-11-12")]
    pub day: String,
    /// The date as a label: "today", "yesterday", "12 Nov".
    pub day_label: String,
    /// The local time the run ended at in the client's time zone, "HH:MM" on a 24-hour clock.
    #[schema(example = "14:02")]
    pub time: String,
    /// The item at its stage now.
    pub item: WaitingItemDto,
    pub heap: ItemHeapDto,
    /// The goal of the run's turn.
    pub goal: GoalDto,
    /// What the run reached; `null` for a run that ended before this was recorded.
    pub reached: Option<RunReachedDto>,
    /// What the run reached, in words: "with context", "defined", "defined (skipped with context)" when it went past
    /// the goal of its turn, "became". `null` when `reached` is.
    pub reached_label: Option<String>,
    /// What the run said it reached.
    pub result: String,
    pub links: Vec<RunLinkDto>,
}

/// A link a run left.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = RunLink)]
pub struct RunLinkDto {
    /// The address.
    pub url: String,
    /// What to show for it: "pull request" for a pull or merge request, else the address without its `https://` or `http://`.
    pub label: String,
    /// Whether it is a pull or merge request.
    pub pull_request: bool,
}

impl RunLinkDto {
    pub fn new(url: &str) -> Self {
        let scheme = ["https://", "http://"].into_iter().find(|scheme| {
            url.get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        });
        let rest = scheme.map_or(url, |scheme| &url[scheme.len()..]);
        let path = rest.find(['/', '?', '#']).map_or("", |at| &rest[at..]);
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let pull_request = path.contains("/pull/") || path.contains("/merge_requests/");
        let label = if pull_request {
            "pull request".to_owned()
        } else {
            rest.to_owned()
        };
        Self {
            url: url.to_owned(),
            label,
            pull_request,
        }
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn a_link_label_drops_either_scheme_and_a_pull_request_is_found_in_the_path_only() {
        let plain = RunLinkDto::new("HTTP://wiki.example/page");
        let query = RunLinkDto::new("https://host.example?u=/pull/1");
        let pull = RunLinkDto::new("https://github.com/acme/app/pull/7#top");

        expect_that!(
            (plain.label.as_str(), plain.pull_request),
            eq(("wiki.example/page", false))
        );
        expect_that!(
            (query.label.as_str(), query.pull_request),
            eq(("host.example?u=/pull/1", false))
        );
        expect_that!((pull.label.as_str(), pull.pull_request), eq(("pull request", true)));
    }
}
