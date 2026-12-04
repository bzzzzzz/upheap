//! Images of a document: their addresses, their types and where a Markdown source names them.
//!
//! An image belongs to an item and is addressed by the SHA-256 of its bytes, written `image:<hex>` in a document's
//! Markdown, so an unchanged image block keeps its block key from one version to the next and a source copied from
//! one version publishes again as it is.

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use sha2::{Digest, Sha256};

use crate::ids::coded_enum;

const SCHEME: &str = "image:";
const SHA_HEX_CHARS: usize = 64;

/// The address of an image: `image:` and the 64 lowercase hex characters of the SHA-256 of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImageAddress(String);

impl ImageAddress {
    /// `None` unless `raw` is `image:` and 64 lowercase hex characters.
    pub fn parse(raw: &str) -> Option<Self> {
        raw.strip_prefix(SCHEME).and_then(Self::from_sha)
    }

    /// `None` unless `sha` is 64 lowercase hex characters.
    pub fn from_sha(sha: &str) -> Option<Self> {
        let valid = sha.len() == SHA_HEX_CHARS && sha.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| Self(sha.to_owned()))
    }

    /// The address of an image with these bytes.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// The hex hash, without the scheme.
    pub fn sha(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ImageAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{SCHEME}{}", self.0)
    }
}

coded_enum! {
    /// The types of image a document takes, by their content types. SVG is not one: it can carry script.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ImageType {
        Png = "image/png",
        Jpeg = "image/jpeg",
        Gif = "image/gif",
        Webp = "image/webp",
    }
}

impl ImageType {
    /// The type `bytes` start as, or `None` for anything else, an empty input and a cut-off header included.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }

    /// The `Content-Type` the image is served with.
    pub const fn content_type(self) -> &'static str {
        self.code()
    }
}

/// The destination of an inline or reference image in a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageDestination {
    /// The destination as the parser read it, with escapes and entities resolved.
    pub destination: String,
    /// Whether the image is written `![a](destination)`, rather than as a reference to a definition elsewhere.
    pub inline: bool,
    /// Where the destination is written in the source, when it is written exactly as read: `![a](./x.png)`,
    /// `![a](<./x y.png>)` or `![a](./x.png "t")`. `None` for a reference image and for a destination written with an
    /// escape or an entity, which replacing could not do without risking other text.
    pub range: Option<Range<usize>>,
}

/// Every image in `source`, in source order, with the same parser options as [`crate::document::split_blocks`].
pub fn image_destinations(source: &str) -> Vec<ImageDestination> {
    /// An image being read: its place in the result, its range, and where its alt text read so far ends.
    struct Open {
        index: usize,
        range: Range<usize>,
        alt_end: usize,
    }
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut found = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Image {
                dest_url, link_type, ..
            }) => {
                open.push(Open {
                    index: found.len(),
                    alt_end: range.start + 2,
                    range,
                });
                found.push(ImageDestination {
                    inline: link_type == LinkType::Inline,
                    range: None,
                    destination: dest_url.into_string(),
                });
            }
            Event::End(TagEnd::Image) => {
                let Some(image) = open.pop() else { continue };
                let entry = &mut found[image.index];
                entry.range = literal_range(source, image.range.clone(), image.alt_end, &entry.destination);
                if let Some(outer) = open.last_mut() {
                    outer.alt_end = outer.alt_end.max(image.range.end);
                }
            }
            _ => {
                if let Some(outer) = open.last_mut() {
                    outer.alt_end = outer.alt_end.max(range.end);
                }
            }
        }
    }
    found
}

/// The range of `destination` after the first `](` that follows the alt text, which ends at `alt_end`, if it is
/// written there exactly. Searching from the alt text's end, not back from the image's, keeps an image nested in the
/// alt text and a `](` in the title from being taken for the destination.
fn literal_range(source: &str, image: Range<usize>, alt_end: usize, destination: &str) -> Option<Range<usize>> {
    let text = source.get(image.clone())?;
    let from = alt_end.checked_sub(image.start)?;
    let after = from + text.get(from..)?.find("](")? + 2;
    let rest = &text[after..];
    let trimmed = rest.trim_start();
    let start = after + (rest.len() - trimmed.len()) + usize::from(trimmed.starts_with('<'));
    let written = text.get(start..)?;
    written
        .starts_with(destination)
        .then(|| image.start + start..image.start + start + destination.len())
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn an_address_is_lowercase_64_hex_after_the_scheme() {
        let sha = "a".repeat(64);

        expect_that!(
            ImageAddress::parse(&format!("image:{sha}")).map(|a| a.to_string()),
            some(eq(&format!("image:{sha}")))
        );
        expect_that!(ImageAddress::parse(&format!("image:{}", "A".repeat(64))), none());
        expect_that!(ImageAddress::parse(&format!("image:{}", "a".repeat(63))), none());
        expect_that!(ImageAddress::parse(&format!("image:{}", "g".repeat(64))), none());
        expect_that!(ImageAddress::parse(&sha), none());
    }

    #[gtest]
    fn an_address_is_the_sha256_of_the_bytes() {
        // sha256("abc")
        expect_that!(
            ImageAddress::from_bytes(b"abc").sha(),
            eq("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[gtest]
    fn each_type_is_found_by_its_first_bytes() {
        expect_that!(
            ImageType::sniff(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            some(eq(ImageType::Png))
        );
        expect_that!(ImageType::sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), some(eq(ImageType::Jpeg)));
        expect_that!(ImageType::sniff(b"GIF87a.."), some(eq(ImageType::Gif)));
        expect_that!(ImageType::sniff(b"GIF89a.."), some(eq(ImageType::Gif)));
        expect_that!(
            ImageType::sniff(b"RIFF\x01\x02\x03\x04WEBPVP8 "),
            some(eq(ImageType::Webp))
        );
    }

    #[gtest]
    fn anything_else_is_not_an_image() {
        expect_that!(
            ImageType::sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            none()
        );
        expect_that!(ImageType::sniff(b""), none());
        expect_that!(ImageType::sniff(&[0x89, b'P', b'N']), none());
        expect_that!(ImageType::sniff(b"RIFF\x01\x02\x03\x04WAVE"), none());
    }

    fn written<'a>(source: &'a str, found: &ImageDestination) -> Option<&'a str> {
        found.range.clone().map(|range| &source[range])
    }

    #[gtest]
    fn a_literal_destination_has_its_range() {
        let source = "![a](./x.png) and ![b](<./x y.png>) and ![c](./z.png \"t\")\n";

        let found = image_destinations(source);

        expect_that!(found.len(), eq(3));
        expect_that!(found[0].destination, eq("./x.png"));
        expect_that!(written(source, &found[0]), some(eq("./x.png")));
        expect_that!(found[1].destination, eq("./x y.png"));
        expect_that!(written(source, &found[1]), some(eq("./x y.png")));
        expect_that!(written(source, &found[2]), some(eq("./z.png")));
    }

    #[gtest]
    fn a_reference_image_or_an_escaped_destination_has_no_range() {
        let source = "![a][ref]\n\n![b](./x\\_y.png)\n\n[ref]: ./r.png\n";

        let found = image_destinations(source);

        expect_that!(found.len(), eq(2));
        expect_that!(found[0].destination, eq("./r.png"));
        expect_that!(found[0].range, none());
        expect_that!(found[1].destination, eq("./x_y.png"));
        expect_that!(found[1].range, none());
    }

    #[gtest]
    fn an_image_in_alt_text_or_a_bracket_in_a_title_keeps_each_range_on_its_destination() {
        let source = "![![b](./y.png)](./x.png)\n\n![a](./z.png \"](./z.png\")\n";

        let found = image_destinations(source);

        expect_that!(found.len(), eq(3));
        expect_that!(found[0].destination, eq("./x.png"));
        expect_that!(found[0].range, some(eq(&(17..24))));
        expect_that!(found[1].destination, eq("./y.png"));
        expect_that!(found[1].range, some(eq(&(7..14))));
        expect_that!(found[2].destination, eq("./z.png"));
        expect_that!(found[2].range, some(eq(&(32..39))));
    }
}
