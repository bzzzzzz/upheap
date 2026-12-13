//! The comment commands: their args and flows, and what they share.

pub mod add;
pub mod list;

use api_types::common::{ItemDto, UserRefDto};
use serde::Serialize;
use uuid::Uuid;

use crate::CliError;
use crate::client::{ClientError, Fetched};
use crate::commands::doc::{AuthorMarks, publisher};
use crate::commands::heap_api::{HeapApi, is_not_found};

impl HeapApi<'_> {
    /// `POST` of `body` to the comments of the item with `key`, which the user typed as `typed`. A `404` is the item
    /// not being there, or the heap not being the caller's, which the server doesn't tell apart.
    pub async fn post_comment(
        &self,
        typed: &str,
        key: &str,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<ItemDto>, CliError> {
        match self
            .client
            .post(&self.path(&["items", key, "comments"]), body, self.token)
            .await
        {
            Ok(item) => Ok(item),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(CliError::NoSuchItem {
                name: typed.to_owned(),
                heap: self.heap.to_string(),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }
}

/// The comments of `item` as lines, oldest first: a head line `c3  Ada, 14:02` with the author and the server's
/// time label (`c3  Ada's agent, 14:02` for one an agent wrote in a run), then the body's lines indented four spaces. Empty when it has none, or when `item` is a list row,
/// which doesn't carry them. `comment list` and `item show` print these.
///
/// A line break in a body stays one; a tab becomes four spaces, as the output would otherwise show it as U+FFFD. The
/// caller prints the lines with [`Output::line`](crate::output::Output::line), which makes control characters
/// harmless.
pub(crate) fn comment_lines(item: &ItemDto, marks: AuthorMarks) -> Vec<String> {
    item.comments
        .iter()
        .flatten()
        .flat_map(|comment| {
            entry_lines(
                comment.number,
                comment.created_by.as_ref(),
                comment.run_id,
                &comment.created_label,
                &comment.body,
                marks,
            )
        })
        .collect()
}

/// One comment as lines: a head line `c3  Ada, 14:02` (`c3  Ada's agent, 14:02` for one an agent wrote in a run, as
/// the web app names it), then the body's lines indented four spaces, blank lines left empty. `comment list`,
/// `item show` and `doc comments` print these, without marks of who wrote them; a brief has them.
pub(crate) fn entry_lines(
    number: u32,
    created_by: Option<&UserRefDto>,
    run_id: Option<Uuid>,
    label: &str,
    body: &str,
    marks: AuthorMarks,
) -> Vec<String> {
    let mut lines = vec![format!("c{number}  {}, {label}", publisher(created_by, run_id, marks))];
    for line in body.lines() {
        lines.push(if line.trim().is_empty() {
            String::new()
        } else {
            format!("    {}", line.replace('\t', "    "))
        });
    }
    lines
}
