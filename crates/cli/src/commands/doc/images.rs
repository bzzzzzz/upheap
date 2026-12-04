//! Uploading the local images a document names, so its source can name them by address.

use std::collections::HashMap;
use std::path::Path;

use domain::document_image::image_destinations;

use crate::CliError;
use crate::client::ClientError;
use crate::commands::UsageError;
use crate::commands::heap_api::HeapApi;

/// Uploads each distinct local file an inline image of `source` names, to the item with `key` (typed as `typed`),
/// and gives the source with each such destination replaced by the image's `image:<sha256>` address, the rest byte for
/// byte. A path is local when it has no URL scheme and doesn't start with `//` or `#`; a relative one starts from
/// `base_dir`. Reference-style images and `image:` addresses are left alone.
pub(super) async fn upload_local_images(
    api: &HeapApi<'_>,
    typed: &str,
    key: &str,
    base_dir: &Path,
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
        let bytes = std::fs::read(&resolved).map_err(|source| UsageError::UnreadableImage {
            path: path.clone(),
            resolved: resolved.display().to_string(),
            source,
        })?;
        let uploaded = api
            .post_document_image(typed, key, bytes)
            .await
            .map_err(|err| refused(err, path))?;
        addresses.insert(path.clone(), uploaded.address);
    }
    let mut rewritten = source.to_owned();
    for (range, path) in replacements.into_iter().rev() {
        rewritten.replace_range(range, &addresses[&path]);
    }
    Ok(rewritten)
}

/// No URL scheme (`^[A-Za-z][A-Za-z0-9+.-]*:`), and not `//…` or `#…`.
fn is_local(destination: &str) -> bool {
    if destination.starts_with("//") || destination.starts_with('#') {
        return false;
    }
    let mut chars = destination.chars();
    let has_scheme = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars
            .skip_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            .next()
            == Some(':');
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
}
