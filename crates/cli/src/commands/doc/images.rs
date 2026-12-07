//! Uploading the local images a document names, so its source can name them by address.

use std::collections::HashMap;
use std::path::Path;

use domain::document_image::image_destinations;

use crate::client::ClientError;
use crate::commands::UsageError;
use crate::commands::heap_api::{HeapApi, RunPathError, run_readable};
use crate::{CliError, Environment};

/// Uploads each distinct local file an inline image of `source` names, to the item with `key` (typed as `typed`),
/// and gives the source with each such destination replaced by the image's `image:<sha256>` address, the rest byte for
/// byte. A path is local when it has no URL scheme and doesn't start with `//` or `#`; a relative one starts from
/// `base_dir`; in a run, each must be under the working directory. Reference-style images and `image:` addresses are
/// left alone.
pub(super) async fn upload_local_images(
    api: &HeapApi<'_>,
    typed: &str,
    key: &str,
    base_dir: &Path,
    env: &Environment,
    source: &str,
) -> Result<String, CliError> {
    let mut replacements = Vec::new();
    for image in image_destinations(source).into_iter().filter(|image| image.inline) {
        if !is_local(&image.destination) {
            continue;
        }
        let Some(range) = image.range else {
            return Err(UsageError::ImagePathNotLiteral {
                path: image.destination,
            }
            .into());
        };
        replacements.push((range, image.destination));
    }
    let mut addresses: HashMap<String, String> = HashMap::new();
    for (_, path) in &replacements {
        if addresses.contains_key(path) {
            continue;
        }
        let resolved = base_dir.join(path);
        let readable = match run_readable(&resolved, env) {
            Ok(readable) => readable,
            Err(RunPathError::Outside { dir }) => {
                return Err(UsageError::ImageOutsideWorkingDir {
                    path: path.clone(),
                    dir,
                }
                .into());
            }
            Err(RunPathError::Unreadable(source)) => {
                return Err(UsageError::UnreadableImage {
                    path: path.clone(),
                    resolved: resolved.display().to_string(),
                    source,
                }
                .into());
            }
        };
        let bytes = read_image(path, &readable)?;
        let uploaded = api
            .post_document_image(typed, key, bytes)
            .await
            .map_err(|err| refused(err, path))?;
        addresses.insert(path.clone(), uploaded.address);
    }
    // From the end of the source back, so a replacement never moves a range still to replace. Not the images' order:
    // an image in another's alt text comes after it but is written before its destination.
    replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut rewritten = source.to_owned();
    for (range, path) in replacements {
        rewritten.replace_range(range, &addresses[&path]);
    }
    Ok(rewritten)
}

/// The most bytes the CLI reads from a local image before it refuses it. Above any server's limit worth setting; it
/// only keeps a wrong path (a device, a huge file) from being read whole.
const MAX_LOCAL_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// The bytes of the regular file at `resolved`, named in the document as `path`.
fn read_image(path: &str, resolved: &Path) -> Result<Vec<u8>, CliError> {
    let unreadable = |source| UsageError::UnreadableImage {
        path: path.to_owned(),
        resolved: resolved.display().to_string(),
        source,
    };
    let metadata = std::fs::metadata(resolved).map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(unreadable(std::io::Error::other("not a regular file")).into());
    }
    if metadata.len() > MAX_LOCAL_IMAGE_BYTES {
        return Err(unreadable(std::io::Error::other("larger than 64 MiB")).into());
    }
    Ok(std::fs::read(resolved).map_err(unreadable)?)
}

/// No URL scheme (`^[A-Za-z][A-Za-z0-9+.-]*:`), and not `//…` or `#…`.
fn is_local(destination: &str) -> bool {
    if destination.starts_with("//") || destination.starts_with('#') {
        return false;
    }
    let mut chars = destination.chars();
    let has_scheme = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))) == Some(':');
    !has_scheme
}

/// The server's refusal of the image at `path`, named by it, or the error as it was.
fn refused(err: CliError, path: &str) -> CliError {
    match &err {
        CliError::Client(ClientError::Problem { problem, .. })
            if matches!(problem.code.as_str(), "unsupported_image" | "image_too_large") =>
        {
            UsageError::ImageRefused {
                path: path.to_owned(),
                reason: problem.title.clone(),
            }
            .into()
        }
        _ => err,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_without_a_scheme_is_local() {
        for local in ["./a.png", "a.png", "../x/a.png", "/abs/a.png", "dir/a:b.png", "C"] {
            assert!(is_local(local), "{local}");
        }
        for remote in [
            "https://x/a.png",
            "image:abc",
            "data:image/png;base64,AA",
            "//x/a.png",
            "#a",
            "mailto:a",
        ] {
            assert!(!is_local(remote), "{remote}");
        }
    }

    #[test]
    fn a_folder_or_a_missing_file_is_not_read() {
        let dir = std::env::temp_dir();

        assert!(read_image("dir", &dir).is_err());
        assert!(read_image("gone.png", &dir.join("upheap-no-such-image.png")).is_err());
    }
}
