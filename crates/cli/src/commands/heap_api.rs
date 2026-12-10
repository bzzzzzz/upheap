//! What the commands that work in a heap share: the calls under the heap's path, finding the heap a command names,
//! and the description and context a flag gives.

use std::path::{Path, PathBuf};

use api_types::me::MeDto;
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::client::{ApiClient, ClientError, Credential, Fetched, NO_QUERY};
use crate::commands::UsageError;
use crate::config::SettingError;
use crate::lookup::{HeapHandle, HeapName, LookupError, find_heap, resolve_heap};
use crate::{App, CliError, Environment};

/// The calls under one heap's path, as one caller.
pub(crate) struct HeapApi<'a> {
    pub client: &'a ApiClient,
    pub token: &'a Credential,
    pub heap: &'a HeapHandle,
}

impl HeapApi<'_> {
    /// `GET` of `resource` under the heap, such as `["items"]`.
    pub async fn get<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        query: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, CliError> {
        Ok(self.client.get(&self.path(resource), query, self.token).await?)
    }

    /// `POST` of `body` to `resource` under the heap.
    pub async fn post<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, CliError> {
        Ok(self.client.post(&self.path(resource), body, self.token).await?)
    }

    /// `POST` of `body` to `resource` under the heap, with the merge `confirm` token when there is one.
    pub async fn post_confirming<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        body: &(impl Serialize + ?Sized),
        confirm: Option<&str>,
    ) -> Result<Fetched<T>, ClientError> {
        self.client
            .post_with_query(&self.path(resource), &confirm_query(confirm), body, self.token)
            .await
    }

    /// `PATCH` of `body` to `resource` under the heap, which is at `version`.
    pub async fn patch<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, CliError> {
        Ok(self
            .client
            .patch(&self.path(resource), body, version, self.token)
            .await?)
    }

    /// `POST` of `body` to `resource` under the heap, which is at `version`.
    pub async fn post_at_version<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, CliError> {
        Ok(self
            .client
            .post_at_version(&self.path(resource), body, version, self.token)
            .await?)
    }

    /// `PUT` of `body` to `resource` under the heap, with no version: the request says what the resource should end up
    /// as.
    pub async fn put_declared<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, CliError> {
        Ok(self.client.put(&self.path(resource), body, self.token).await?)
    }

    /// `PUT` of `body` to `resource` under the heap, which is at `version`.
    pub async fn put<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, CliError> {
        Ok(self
            .client
            .put_at_version(&self.path(resource), body, version, self.token)
            .await?)
    }

    /// The path of `resource` under the heap.
    pub fn path<'p>(&'p self, resource: &[&'p str]) -> Vec<&'p str> {
        let mut path = vec!["teams", self.heap.team.as_str(), "heaps", self.heap.heap.as_str()];
        path.extend_from_slice(resource);
        path
    }
}

/// The calls under one team's path, as one caller.
pub(crate) struct TeamApi<'a> {
    pub client: &'a ApiClient,
    pub token: &'a Credential,
    pub team: &'a str,
}

impl TeamApi<'_> {
    /// `GET` of `resource` under the team, such as `["tags"]`, or the team itself for none.
    pub async fn get<T: DeserializeOwned>(&self, resource: &[&str]) -> Result<Fetched<T>, ClientError> {
        self.client.get(&self.path(resource), NO_QUERY, self.token).await
    }

    /// `POST` of `body` to `resource` under the team.
    pub async fn post<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, ClientError> {
        self.client.post(&self.path(resource), body, self.token).await
    }

    /// `POST` of `body` to `resource` under the team, which is at `version`.
    pub async fn post_at_version<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, ClientError> {
        self.client
            .post_at_version(&self.path(resource), body, version, self.token)
            .await
    }

    /// `PATCH` of `body` to `resource` under the team, which is at `version`.
    pub async fn patch<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, ClientError> {
        self.client.patch(&self.path(resource), body, version, self.token).await
    }

    /// `PUT` of `body` to `resource` under the team, which is at `version`.
    pub async fn put<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
    ) -> Result<Fetched<T>, ClientError> {
        self.client
            .put_at_version(&self.path(resource), body, version, self.token)
            .await
    }

    /// `POST` of `body` to `resource` under the team, with the merge `confirm` token when there is one.
    pub async fn post_confirming<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        body: &(impl Serialize + ?Sized),
        confirm: Option<&str>,
    ) -> Result<Fetched<T>, ClientError> {
        self.client
            .post_with_query(&self.path(resource), &confirm_query(confirm), body, self.token)
            .await
    }

    /// `PATCH` of `body` to `resource` under the team, which is at `version`, with the merge `confirm` token when
    /// there is one.
    pub async fn patch_confirming<T: DeserializeOwned>(
        &self,
        resource: &[&str],
        version: u32,
        body: &(impl Serialize + ?Sized),
        confirm: Option<&str>,
    ) -> Result<Fetched<T>, ClientError> {
        self.client
            .patch_with_query(&self.path(resource), &confirm_query(confirm), body, version, self.token)
            .await
    }

    fn path<'p>(&'p self, resource: &[&'p str]) -> Vec<&'p str> {
        let mut path = vec!["teams", self.team];
        path.extend_from_slice(resource);
        path
    }
}

/// The query that confirms a merge: `confirm_reach` with the token the refusal named.
fn confirm_query(confirm: Option<&str>) -> Vec<(&'static str, &str)> {
    confirm.map(|token| ("confirm_reach", token)).into_iter().collect()
}

/// Whether the server answered `404`: the thing isn't there, or the heap isn't the caller's, which it doesn't tell
/// apart.
pub(crate) fn is_not_found(err: &ClientError) -> bool {
    matches!(err, ClientError::Problem { problem, .. } if problem.status == 404)
}

/// The handle of the heap `name` names: complete as typed, or looked up among the caller's heaps in `GET /me`.
pub(crate) async fn resolve_heap_handle(
    name: HeapName<'_>,
    client: &ApiClient,
    token: &Credential,
) -> Result<HeapHandle, CliError> {
    if let Some(handle) = name.to_handle() {
        return Ok(handle);
    }
    let me = client.get::<MeDto>(&["me"], NO_QUERY, token).await?;
    Ok(resolve_heap(name, &me.value)?)
}

/// The heap a command works in, from `--heap`, the environment or the config file, as typed.
pub(crate) fn named_heap<'a>(flag: Option<&'a str>, app: &'a App) -> Result<HeapName<'a>, CliError> {
    let typed = app.heap_name(flag).ok_or(SettingError::NoHeap)?;
    Ok(HeapName::parse(typed)?)
}

/// The heap `--parent` names, among the caller's, with its ID for the request. The caller checks its team against the
/// child's with [`ensure_same_team`].
pub(crate) fn resolve_parent(typed: &str, me: &MeDto) -> Result<(HeapHandle, Uuid), CliError> {
    let (handle, heap) = find_heap(HeapName::parse(typed)?, me)?;
    let id = heap.heap.id;
    Ok((handle, id))
}

/// Refuses a parent that isn't in `team`, the team of the heap going under it, before the server says `not_found`.
pub(crate) fn ensure_same_team(parent: &HeapHandle, team: &str) -> Result<(), LookupError> {
    if parent.team == team {
        Ok(())
    } else {
        Err(LookupError::ParentInOtherTeam { team: team.to_owned() })
    }
}

/// The description a flag gives: its text, or all of stdin for `-`, less the newline that ends it.
pub(crate) async fn read_description(raw: &str, app: &App) -> Result<String, CliError> {
    read_text_flag(raw, "--description", app).await
}

/// The text a flag called `flag` gives: its value, or all of stdin for `-`, less the newline that ends it.
pub(crate) async fn read_text_flag(raw: &str, flag: &'static str, app: &App) -> Result<String, CliError> {
    if raw != "-" {
        return Ok(raw.to_owned());
    }
    let text = app.read_stdin(flag).await?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    Ok(text.strip_suffix('\r').unwrap_or(text).to_owned())
}

/// The context a flag gives: the text of the file at `path`, or all of stdin for `-`.
pub(crate) async fn read_context(path: &str, app: &App) -> Result<String, CliError> {
    read_text_file(path, "--context-file", app).await
}

/// The text of the file at `path`, or all of stdin for `-`, which the flag `flag` gave.
pub(crate) async fn read_text_file(path: &str, flag: &'static str, app: &App) -> Result<String, CliError> {
    if path == "-" {
        return Ok(app.read_stdin(flag).await?);
    }
    let unreadable = |source| UsageError::UnreadableFile {
        flag,
        path: path.to_owned(),
        source,
    };
    let readable = match run_readable(Path::new(path), &app.env) {
        Ok(readable) => readable,
        Err(RunPathError::Unreadable(source)) => return Err(unreadable(source).into()),
        Err(RunPathError::Outside { dir }) => {
            return Err(UsageError::FileOutsideWorkingDir {
                flag,
                path: path.to_owned(),
                dir,
            }
            .into());
        }
    };
    std::fs::read_to_string(readable).map_err(|source| unreadable(source).into())
}

/// Why a run can't read a file.
pub(crate) enum RunPathError {
    /// The file is not under the working directory, which is named here.
    Outside { dir: String },
    /// The file can't be found.
    Unreadable(std::io::Error),
}

/// The path to read for the file `path`. Outside a run or a review, `path` as it is. In a run or a review, the canonical path of `path`
/// (relative to the working directory), which must be under the working directory: a `..` or a symlink that leads
/// out of it is refused. Reading the canonical path, not `path`, closes the ordinary symlink case; a file swapped for
/// a symlink between this check and the read is not handled.
pub(crate) fn run_readable(path: &Path, env: &Environment) -> Result<PathBuf, RunPathError> {
    if env.run.is_none() && env.review.is_none() {
        return Ok(path.to_path_buf());
    }
    let dir = env.working_dir.as_deref();
    let outside = || RunPathError::Outside {
        dir: dir.map_or_else(|| "the working directory".to_owned(), |dir| dir.display().to_string()),
    };
    let root = dir.and_then(|dir| dir.canonicalize().ok()).ok_or_else(outside)?;
    let canonical = root.join(path).canonicalize().map_err(RunPathError::Unreadable)?;
    if canonical.starts_with(&root) {
        Ok(canonical)
    } else {
        Err(outside())
    }
}

/// A context's lines for printing under a heading, each indented two spaces. One line at a time, so the newlines
/// stay and anything else that moves the cursor doesn't. `lines` also drops the `\r` of CRLF text, and a tab becomes
/// spaces, as the output would otherwise show it as U+FFFD.
pub(crate) fn indented_context(text: &str) -> impl Iterator<Item = String> {
    text.lines().map(|line| format!("  {}", line.replace('\t', "    ")))
}
