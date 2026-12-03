//! The document commands: their args and flows, and what they share.

pub mod add;
pub mod list;
pub mod revise;
pub mod show;

use api_types::common::UserRefDto;
use api_types::documents::{DocumentDto, DocumentVersionDto, PublishDocumentDto};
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

/// The title and Markdown to publish from `--file` and `--title`: the title is `--title`, else the rest of the first
/// line of the source that starts with `# `. The server trims it and limits it.
pub(super) async fn read_publication(
    file: &str,
    title: Option<String>,
    app: &App,
) -> Result<PublishDocumentDto, CliError> {
    let source = read_text_file(file, "--file", app).await?;
    let title = match title.or_else(|| heading_title(&source)) {
        Some(title) => title,
        None => return Err(UsageError::NoDocumentTitle.into()),
    };
    Ok(PublishDocumentDto { title, source })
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

/// Who published a version: the person, or `Ada's agent` for a run, as the web app names them.
pub(crate) fn publisher(created_by: Option<&UserRefDto>, run_id: Option<Uuid>) -> String {
    let name = created_by.map_or("Someone", |user| user.display_name.as_str());
    let agent = if run_id.is_some() { "'s agent" } else { "" };
    format!("{name}{agent}")
}

/// A row for each document of the item `key`: its name, its latest title, its latest version and who published that,
/// with when. `doc list` and `item show` print these.
pub(crate) fn document_rows(key: &str, documents: &[DocumentDto]) -> Vec<Vec<Cell>> {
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
                    publisher(latest.created_by.as_ref(), latest.run_id),
                    latest.created_label
                )),
            ])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::heading_title;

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
