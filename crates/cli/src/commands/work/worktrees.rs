//! The worktrees a review works in under `--root`: one fresh `git worktree` of each clone in the item's directory, so
//! the review can open a docs pull request without touching the clone the item's own runs use (its branch, its
//! uncommitted work, its caches). Git runs as the person, and never asks for a password or an ssh passphrase.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The branch a review makes its pull requests on, in every worktree.
pub(super) fn review_branch(run_id: &str) -> String {
    format!("upheap-review/{run_id}")
}

/// A worktree made for a review.
pub(super) struct Worktree {
    /// The item's clone it belongs to.
    clone: PathBuf,
    /// The clone's directory name, which is also the worktree's name in the review directory.
    pub name: String,
}

/// Makes, in `review_dir`, a detached worktree of the default branch of each clone: a direct child of `item_dir` with
/// a `.git` entry, in name order, as `<review dir>/<clone name>`. `git fetch` comes first; a failed one is a warning,
/// and the worktree is made from what the clone has. A clone whose worktree can't be made is skipped with a warning.
/// Blocking.
pub(super) fn make(item_dir: &Path, review_dir: &Path, run_id: &str) -> io::Result<Vec<Worktree>> {
    let mut clones = Vec::new();
    for entry in std::fs::read_dir(item_dir)? {
        let path = entry?.path();
        if path.join(".git").exists() {
            clones.push(path);
        }
    }
    clones.sort();
    let mut worktrees = Vec::new();
    for clone in clones {
        let Some(name) = clone.file_name().map(|name| name.to_string_lossy().into_owned()) else {
            continue;
        };
        if !git(&clone, &["fetch", "--quiet", "origin"]) {
            tracing::warn!(run_id, clone = %name, "git fetch failed: the review's worktree is from what the clone has");
        }
        let path = review_dir.join(&name);
        let added = git(
            &clone,
            &["worktree", "add", "--detach", &path.to_string_lossy(), "origin/HEAD"],
        );
        if added {
            worktrees.push(Worktree { clone, name });
        } else {
            tracing::warn!(run_id, clone = %name, "git worktree add failed: the clone is left out of the review");
        }
    }
    tracing::info!(run_id, worktrees = worktrees.len(), "made the review's worktrees");
    Ok(worktrees)
}

/// Removes the worktrees in `review_dir` and, from each clone, their registration and the review's branch; the
/// directory itself is the caller's. Failures are warnings; a clone without the branch (the review made none) is not
/// one. Blocking.
pub(super) fn remove(review_dir: &Path, worktrees: &[Worktree], run_id: &str) {
    for worktree in worktrees {
        if let Err(err) = std::fs::remove_dir_all(review_dir.join(&worktree.name)) {
            tracing::warn!(run_id, clone = %worktree.name, error = %err, "couldn't remove the review's worktree");
        }
    }
    for worktree in worktrees {
        if !git(&worktree.clone, &["worktree", "prune"]) {
            tracing::warn!(run_id, clone = %worktree.name, "git worktree prune failed");
        }
        git(&worktree.clone, &["branch", "-D", &review_branch(run_id)]);
    }
}

/// Runs `git -C <clone> <args>`; whether it succeeded.
fn git(clone: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(clone)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(
            std::env::var_os("GIT_SSH_COMMAND")
                .is_none()
                .then_some(("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
