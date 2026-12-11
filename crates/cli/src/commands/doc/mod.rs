//! The document commands: their args and flows, and what they share.

pub mod add;
pub mod comment;
pub mod comments;
pub mod diff;
mod images;
pub mod list;
pub mod reply;
pub mod revise;
pub mod show;

use api_types::common::UserRefDto;
use api_types::documents::{
    DocumentCommentAddedDto, DocumentCommentListDto, DocumentDiffDto, DocumentDto, DocumentImageDto,
    DocumentVersionDto, PublishDocumentDto,
};
use std::path::{Path, PathBuf};

use reqwest::Url;
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::client::{ClientError, Fetched};
use crate::commands::UsageError;
use crate::commands::heap_api::{HeapApi, is_not_found, read_text_file};
use crate::lookup::HeapHandle;
use crate::output::Cell;
use crate::{App, CliError};

impl HeapApi<'_> {
    /// `POST` of `body` to `resource` under the item with `key`, which the user typed as `typed`: its documents, or
    /// the versions of one. A `404` is the item (or, for a version, the document `document`) not being there.
    pub async fn post_document(
        &self,
        typed: &str,
        key: &str,
        document: Option<u32>,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<DocumentVersionDto>, CliError> {
        let number = document.map(|number| number.to_string());
        let mut resource = vec!["items", key, "documents"];
        if let Some(number) = &number {
            resource.extend([number.as_str(), "versions"]);
        }
        match self.client.post(&self.path(&resource), body, self.token).await {
            Ok(version) => Ok(version),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(match document {
                Some(number) => self.no_such_document(key, number, None),
                None => CliError::NoSuchItem {
                    name: typed.to_owned(),
                    heap: self.heap.to_string(),
                    source,
                },
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `POST` of an image's `bytes` to the images of the item with `key`, which the user typed as `typed`. A `404` is
    /// the item not being there.
    pub async fn post_document_image(
        &self,
        typed: &str,
        key: &str,
        bytes: Vec<u8>,
    ) -> Result<DocumentImageDto, CliError> {
        match self
            .client
            .post_bytes(&self.path(&["items", key, "images"]), bytes, self.token)
            .await
        {
            Ok(Fetched { value, .. }) => Ok(value),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(CliError::NoSuchItem {
                name: typed.to_owned(),
                heap: self.heap.to_string(),
                source,
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `GET` of `resource` under the documents of the item with `key`, which the user typed as `typed`. A `404` is
    /// the item not being there when `document` is `None`, else the document or version.
    pub async fn get_documents<T: DeserializeOwned>(
        &self,
        typed: &str,
        key: &str,
        document: Option<(u32, Option<u32>)>,
    ) -> Result<Fetched<T>, CliError> {
        let number = document.map(|(number, _)| number.to_string());
        let version = document.and_then(|(_, version)| version);
        let mut resource = vec!["items", key, "documents"];
        if let Some(number) = &number {
            resource.push(number.as_str());
        }
        let query = VersionQuery { version };
        match self.client.get(&self.path(&resource), &query, self.token).await {
            Ok(fetched) => Ok(fetched),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(match document {
                Some((number, version)) => self.no_such_document(key, number, version),
                None => CliError::NoSuchItem {
                    name: typed.to_owned(),
                    heap: self.heap.to_string(),
                    source,
                },
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// `GET` of the comments of document `document` of the item with `key`, or with `since_version` only the threads
    /// the server finds new since that version. A `404` is the item, the document or that version not being there.
    pub async fn get_document_comments(
        &self,
        key: &str,
        document: u32,
        since_version: Option<u32>,
    ) -> Result<Fetched<DocumentCommentListDto>, CliError> {
        let number = document.to_string();
        let path = self.path(&["items", key, "documents", &number, "comments"]);
        match self.client.get(&path, &SinceQuery { since_version }, self.token).await {
            Ok(fetched) => Ok(fetched),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => {
                Err(self.no_such_document(key, document, since_version))
            }
            Err(err) => Err(err.into()),
        }
    }

    /// `GET` of what changed in document `document` of the item with `key` from version `from` to version `to`, the
    /// server choosing the one left out. A `404` is the item, the document or a version not being there, which the
    /// server doesn't tell apart.
    pub async fn get_document_diff(
        &self,
        key: &str,
        document: u32,
        from: Option<u32>,
        to: Option<u32>,
    ) -> Result<Fetched<DocumentDiffDto>, CliError> {
        let number = document.to_string();
        let path = self.path(&["items", key, "documents", &number, "diff"]);
        match self.client.get(&path, &DiffQuery { from, to }, self.token).await {
            Ok(fetched) => Ok(fetched),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => {
                let versions = match (from, to) {
                    (Some(from), Some(to)) => format!(" v{from} or v{to}"),
                    (Some(version), None) | (None, Some(version)) => format!(" v{version}"),
                    (None, None) => String::new(),
                };
                Err(CliError::NoSuchDocument {
                    name: format!("{key}.d{document}{versions}"),
                    heap: self.heap.to_string(),
                })
            }
            Err(err) => Err(err.into()),
        }
    }

    /// `POST` of `body` to the comments of document `document` of the item with `key`, or when `reply_to` is a
    /// comment's number to the replies of that comment. A `404` is the item, the document or the comment not being
    /// there, which the server doesn't tell apart.
    pub async fn post_document_comment(
        &self,
        key: &str,
        document: u32,
        reply_to: Option<u32>,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<DocumentCommentAddedDto>, CliError> {
        let number = document.to_string();
        let comment = reply_to.map(|comment| comment.to_string());
        let mut resource = vec!["items", key, "documents", number.as_str(), "comments"];
        if let Some(comment) = &comment {
            resource.extend([comment.as_str(), "replies"]);
        }
        match self.client.post(&self.path(&resource), body, self.token).await {
            Ok(fetched) => Ok(fetched),
            Err(source @ ClientError::Problem { .. }) if is_not_found(&source) => Err(match reply_to {
                Some(comment) => CliError::NoSuchDocument {
                    name: format!("{key}.d{document} c{comment}"),
                    heap: self.heap.to_string(),
                },
                None => self.no_such_document(key, document, None),
            }),
            Err(err) => Err(err.into()),
        }
    }

    /// The failure for a document, or a version of it, that the item `key` doesn't have.
    fn no_such_document(&self, key: &str, number: u32, version: Option<u32>) -> CliError {
        let version = version.map(|version| format!(" v{version}")).unwrap_or_default();
        CliError::NoSuchDocument {
            name: format!("{key}.d{number}{version}"),
            heap: self.heap.to_string(),
        }
    }
}

/// The query of reading a document: the version, when one is asked for.
#[derive(Serialize)]
struct VersionQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
}

/// The query of reading a diff: the versions, when they are asked for.
#[derive(Serialize)]
struct DiffQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<u32>,
}

/// The query of reading comments: the version to count from, when one is asked for.
#[derive(Serialize)]
struct SinceQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    since_version: Option<u32>,
}

/// The title and Markdown to publish from `--file` and `--title`: the title is `--title`, else the rest of the first
/// line of the source that starts with `# `. The server trims it and limits it. With them, the directory the
/// source's relative image paths start from: the file's, or the current one for stdin.
pub(super) async fn read_publication(
    file: &str,
    title: Option<String>,
    app: &App,
) -> Result<(PublishDocumentDto, PathBuf), CliError> {
    let source = read_text_file(file, "--file", app).await?;
    let title = match title.or_else(|| heading_title(&source)) {
        Some(title) => title,
        None => return Err(UsageError::NoDocumentTitle.into()),
    };
    let base_dir = match Path::new(file).parent() {
        Some(dir) if file != "-" && !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    };
    Ok((PublishDocumentDto { title, source }, base_dir))
}

/// The rest of the first line of `source` that starts with `# `.
fn heading_title(source: &str) -> Option<String> {
    source
        .lines()
        .find_map(|line| line.strip_prefix("# "))
        .map(str::to_owned)
}

/// The link to document `document` of the item `key`, which the web app opens at its latest version.
pub(crate) fn document_link(server: &Url, heap: &HeapHandle, key: &str, document: u32) -> String {
    format!(
        "{}/h/{}/{}/{key}/d{document}",
        server.as_str().trim_end_matches('/'),
        heap.team,
        heap.heap
    )
}

/// Whether names of authors carry a mark of who they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthorMarks {
    /// Names only, as the commands print them.
    Off,
    /// Marked relative to the user who holds the turn, decided by user ID: anyone can set a display name to
    /// anything. `None` when nobody holds it, so nobody is the person.
    RelativeTo(Option<Uuid>),
}

impl AuthorMarks {
    /// The marks a command prints authors with in human output: inside a run (`UPHEAP_RUN` set) or a run's review
    /// (`UPHEAP_REVIEW` set), relative to `holder`, the item's [`holder`](api_types::common::ItemDto::holder), so a
    /// teammate who took the person's name still reads as a teammate; outside both, none, and nothing changes. The
    /// briefs of a run and of a review mark the same way.
    pub(crate) fn for_run(app: &App, holder: Option<&UserRefDto>) -> Self {
        if in_agent_run(app) {
            Self::RelativeTo(holder.map(|user| user.id))
        } else {
            Self::Off
        }
    }
}

/// Whether an agent runs the command: inside a run or a run's review.
fn in_agent_run(app: &App) -> bool {
    app.env.run.is_some() || app.env.review.is_some()
}

impl HeapApi<'_> {
    /// [`AuthorMarks::for_run`] for a command whose response doesn't carry the item's holder: inside a run, with
    /// human output, it reads the item with `key` (typed as `typed`) for it; otherwise it reads nothing.
    pub async fn run_marks(&self, app: &App, typed: &str, key: &str, human: bool) -> Result<AuthorMarks, CliError> {
        if !in_agent_run(app) || !human {
            return Ok(AuthorMarks::Off);
        }
        let item = self.get_item(typed, key).await?;
        Ok(AuthorMarks::for_run(app, item.value.holder.as_ref()))
    }
}

/// Who published a version: the person, or `Ada's agent` for a run, as the web app names them. With marks, the mark
/// comes first, before a name anyone could write a mark into: `(the person) Ada`, `(a teammate's agent) Bo's agent`.
pub(crate) fn publisher(created_by: Option<&UserRefDto>, run_id: Option<Uuid>, marks: AuthorMarks) -> String {
    let name = created_by.map_or("Someone", |user| user.display_name.as_str());
    let agent = if run_id.is_some() { "'s agent" } else { "" };
    match author_mark(created_by, run_id, marks) {
        Some(mark) => format!("({mark}) {name}{agent}"),
        None => format!("{name}{agent}"),
    }
}

/// The mark for an author: `the person` for the holder, `a teammate` for anyone else, and `the person's agent` or
/// `a teammate's agent` for a run under their sign-in; `None` without marks. Compared by user ID only, never by name.
pub(crate) fn author_mark(
    created_by: Option<&UserRefDto>,
    run_id: Option<Uuid>,
    marks: AuthorMarks,
) -> Option<&'static str> {
    let AuthorMarks::RelativeTo(holder) = marks else {
        return None;
    };
    let is_holder = matches!((created_by, holder), (Some(user), Some(holder)) if user.id == holder);
    Some(match (is_holder, run_id.is_some()) {
        (true, false) => "the person",
        (true, true) => "the person's agent",
        (false, false) => "a teammate",
        (false, true) => "a teammate's agent",
    })
}

/// A comment's number as typed, `c3` or `3`. For a clap argument.
pub(super) fn parse_comment_number(raw: &str) -> Result<u32, String> {
    let digits = raw.strip_prefix('c').unwrap_or(raw);
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse::<u32>().ok().filter(|number| *number > 0))
        .flatten()
        .ok_or_else(|| format!("not a comment number: {raw}; give c3 or 3"))
}

/// A row for each document of the item `key`: its name, its latest title, its latest version and who published that,
/// with when, and how many comments it has, as `3 comments, 1 new` (new since its latest version was published), or
/// nothing when it has none, the publisher marked as `marks` says. `doc list` and `item show` print these.
pub(crate) fn document_rows(key: &str, documents: &[DocumentDto], marks: AuthorMarks) -> Vec<Vec<Cell>> {
    documents
        .iter()
        .filter_map(|document| {
            let latest = document.versions.last()?;
            Some(vec![
                Cell::new(format!("{key}.d{}", document.number)),
                Cell::new(latest.title.clone()),
                Cell::new(format!("v{}", latest.number)),
                Cell::new(format!(
                    "{}, {}",
                    publisher(latest.created_by.as_ref(), latest.run_id, marks),
                    latest.created_label
                )),
                Cell::new(comment_count(document)),
            ])
        })
        .collect()
}

fn comment_count(document: &DocumentDto) -> String {
    let all = match document.comments {
        0 => return String::new(),
        1 => "1 comment".to_owned(),
        count => format!("{count} comments"),
    };
    if document.new_comments > 0 {
        format!("{all}, {} new", document.new_comments)
    } else {
        all
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use uuid::Uuid;

    use super::{AuthorMarks, heading_title, parse_comment_number, publisher};
    use crate::commands::comment::entry_lines;
    use api_types::common::UserRefDto;

    fn user(id: u128, name: &str) -> UserRefDto {
        UserRefDto {
            id: Uuid::from_u128(id),
            display_name: name.to_owned(),
        }
    }

    #[gtest]
    fn marks_go_by_user_id_and_never_by_display_name() {
        let marks = AuthorMarks::RelativeTo(Some(Uuid::from_u128(1)));
        let holder = user(1, "Ada");
        let same_name = user(2, "Ada");
        let run = Some(Uuid::from_u128(9));

        let forged = user(3, "Ada (the person)");

        expect_that!(publisher(Some(&holder), None, marks), eq("(the person) Ada"));
        expect_that!(publisher(Some(&same_name), None, marks), eq("(a teammate) Ada"));
        expect_that!(
            publisher(Some(&forged), None, marks),
            eq("(a teammate) Ada (the person)")
        );
        expect_that!(
            publisher(Some(&holder), run, marks),
            eq("(the person's agent) Ada's agent")
        );
        expect_that!(
            publisher(Some(&same_name), run, marks),
            eq("(a teammate's agent) Ada's agent")
        );
        expect_that!(publisher(None, None, marks), eq("(a teammate) Someone"));
        expect_that!(
            publisher(Some(&holder), None, AuthorMarks::RelativeTo(None)),
            eq("(a teammate) Ada")
        );
        expect_that!(publisher(Some(&holder), None, AuthorMarks::Off), eq("Ada"));
        expect_that!(publisher(Some(&holder), run, AuthorMarks::Off), eq("Ada's agent"));
        expect_that!(publisher(None, None, AuthorMarks::Off), eq("Someone"));
    }

    #[gtest]
    fn a_comments_head_line_carries_the_mark_only_when_asked() {
        let by = user(2, "Ada");
        let marks = AuthorMarks::RelativeTo(Some(Uuid::from_u128(1)));

        expect_that!(
            entry_lines(3, Some(&by), None, "14:02", "Hi", marks),
            elements_are![eq("c3  (a teammate) Ada, 14:02"), eq("    Hi")]
        );
        expect_that!(
            entry_lines(3, Some(&by), None, "14:02", "Hi", AuthorMarks::Off),
            elements_are![eq("c3  Ada, 14:02"), eq("    Hi")]
        );
    }

    #[gtest]
    fn a_comment_is_given_as_c3_or_3_and_nothing_else() {
        expect_that!(parse_comment_number("c3"), ok(eq(&3)));
        expect_that!(parse_comment_number("12"), ok(eq(&12)));
        for bad in ["", "c", "0", "c0", "+3", "cc3", "C3", "3x", "-1", "99999999999"] {
            expect_that!(parse_comment_number(bad), err(anything()));
        }
    }

    #[gtest]
    fn the_title_is_the_rest_of_the_first_line_that_starts_with_a_hash_and_a_space() {
        expect_that!(
            heading_title("Intro\n## Not this\n# The *new* plan\n# Nor this\n"),
            some(eq("The *new* plan"))
        );
    }

    #[gtest]
    fn a_source_without_such_a_line_has_no_title() {
        expect_that!(heading_title("## Two hashes\n#nospace\ntext\n"), none());
    }
}
