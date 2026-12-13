//! What an HTML block leaves open at its end. The server appends its height script after the block's HTML, and a
//! block that ends inside a comment, a tag, or an element whose content the parser reads as text (`<textarea>`,
//! `<style>`) would swallow that script as text. [`close_left_open`] says what to put between them.
//!
//! This is the HTML tokenizer cut down to what decides where the block's markup ends. It doesn't know foreign content
//! (`<svg>`, `<math>`) or the escaped states of script text. There a wrong guess can add a stray closer, which the
//! parser ignores or shows as a few characters, or miss one, which leaves the frame at its default height as before.

/// Elements whose content is read as text up to their own end tag: RCDATA (`textarea`, `title`) and raw text.
/// `noscript` is raw text because the frame runs scripts. `plaintext` has no end tag and isn't here.
const TEXT_ELEMENTS: [&str; 9] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript",
];

/// The markup that closes what `html` leaves open at its end, so that what follows it is parsed as markup again:
/// `-->` for a comment, `>` for a tag (after the quote of a quoted attribute value left open), `</textarea>` for an
/// element whose content is read as text, or both for such an element whose start tag is left open. Empty when
/// nothing is left open, and after `<plaintext>`, which nothing closes.
pub fn close_left_open(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut at = 0;
    while let Some(offset) = bytes[at..].iter().position(|&b| b == b'<') {
        at += offset + 1;
        let rest = &bytes[at..];
        let skipped = match rest.first() {
            Some(b'!') if rest.starts_with(b"!--") => comment_end(&rest[3..]).map(|end| 3 + end).ok_or("-->".into()),
            Some(b'/') if rest.get(1).is_some_and(u8::is_ascii_alphabetic) => skip_tag(rest, 1).map(|(_, end)| end),
            // A bogus comment (`<!doctype html>`, `<?xml ...>`, `</ >`) ends at the first `>`.
            Some(b'!' | b'?' | b'/') => find(rest, b">").map(|end| end + 1).ok_or(">".into()),
            Some(c) if c.is_ascii_alphabetic() => skip_start_tag(rest),
            // A `<` not followed by a tag is text.
            _ => Ok(0),
        };
        match skipped {
            Ok(len) => at += len,
            Err(closer) => return closer,
        }
    }
    String::new()
}

/// Where a comment whose text starts at `text[0]` ends, just after its `-->` (or `--!>`, or the `>` of `<!-->` and
/// `<!--->`), or `None` if it doesn't end.
fn comment_end(text: &[u8]) -> Option<usize> {
    if text.starts_with(b">") {
        return Some(1);
    }
    if text.starts_with(b"->") {
        return Some(2);
    }
    let mut at = 0;
    while let Some(offset) = find(&text[at..], b"--") {
        let after_dashes = at + offset + 2;
        let rest = &text[after_dashes..];
        if rest.starts_with(b">") {
            return Some(after_dashes + 1);
        }
        if rest.starts_with(b"!>") {
            return Some(after_dashes + 2);
        }
        at = after_dashes - 1;
    }
    None
}

/// Skips a start tag at `rest[0]` and, if its element's content is read as text, that text and its end tag. Returns
/// how far the markup was skipped, or what closes what is left open.
fn skip_start_tag(rest: &[u8]) -> Result<usize, String> {
    let (name, tag_end) = match skip_tag(rest, 0) {
        Ok(tag) => tag,
        Err(closer) => return Err(closer + &end_tag_if_text(&tag_name(rest, 0))),
    };
    if name == "plaintext" {
        return Err(String::new());
    }
    if !TEXT_ELEMENTS.contains(&name.as_str()) {
        return Ok(tag_end);
    }
    let mut at = tag_end;
    while let Some(offset) = find(&rest[at..], b"</") {
        let end_tag = at + offset;
        let after_name = end_tag + 2 + name.len();
        let names_element = rest
            .get(end_tag + 2..after_name)
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name.as_bytes()));
        let name_ends = rest.get(after_name).is_none_or(|&b| ends_name(b));
        if names_element && name_ends {
            return skip_tag(rest, end_tag + 2).map(|(_, end)| end);
        }
        at = end_tag + 2;
    }
    Err(format!("</{name}>"))
}

/// Skips the tag whose name starts at `rest[name_at]`: its name, then its attributes up to the `>` that isn't in a
/// quoted value. Returns the tag's name, lowercased, and where the tag ends, just after its `>`; or, if it doesn't
/// end, what closes it.
fn skip_tag(rest: &[u8], name_at: usize) -> Result<(String, usize), String> {
    let name = tag_name(rest, name_at);
    let mut state = Attributes::BeforeName;
    for (at, &b) in rest.iter().enumerate().skip(name_at + name.len()) {
        state = match state {
            Attributes::Quoted(quote) if b == quote => Attributes::BeforeName,
            Attributes::Quoted(_) => state,
            _ if b == b'>' => return Ok((name, at + 1)),
            Attributes::BeforeName if is_space(b) || b == b'/' => state,
            // An `=` here starts an attribute named `=`, not a value.
            Attributes::BeforeName => Attributes::Name,
            Attributes::Name if b == b'=' => Attributes::BeforeValue,
            Attributes::Name if b == b'/' => Attributes::BeforeName,
            Attributes::Name => state,
            Attributes::BeforeValue if is_space(b) => state,
            Attributes::BeforeValue if b == b'"' || b == b'\'' => Attributes::Quoted(b),
            Attributes::BeforeValue | Attributes::Unquoted if is_space(b) => Attributes::BeforeName,
            Attributes::BeforeValue | Attributes::Unquoted => Attributes::Unquoted,
        };
    }
    Err(match state {
        Attributes::Quoted(quote) => format!("{}>", char::from(quote)),
        _ => ">".to_owned(),
    })
}

/// Where the tokenizer is inside a tag, after its name.
#[derive(Clone, Copy)]
enum Attributes {
    /// Before an attribute's name.
    BeforeName,
    /// In an attribute's name, or after it, where an `=` starts its value.
    Name,
    /// After an attribute's `=`, before its value.
    BeforeValue,
    /// In a value quoted with this byte.
    Quoted(u8),
    /// In a value without quotes.
    Unquoted,
}

/// The lowercased name of the tag that starts at `rest[name_at]`: up to a space, `/` or `>`.
fn tag_name(rest: &[u8], name_at: usize) -> String {
    let name = &rest[name_at..];
    let len = name.iter().position(|&b| ends_name(b)).unwrap_or(name.len());
    String::from_utf8_lossy(&name[..len]).to_ascii_lowercase()
}

/// The end tag of an element `name` if its content is read as text, so that it has to be closed too.
fn end_tag_if_text(name: &str) -> String {
    if TEXT_ELEMENTS.contains(&name) {
        format!("</{name}>")
    } else {
        String::new()
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn ends_name(b: u8) -> bool {
    is_space(b) || b == b'/' || b == b'>'
}

/// The HTML tokenizer's whitespace: tab, line feed, form feed, carriage return and space.
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn closes_nothing_when_nothing_is_left_open() {
        let blocks = [
            "",
            "<!doctype html><title>T</title><b>Hi</b>",
            "<style>p > b { color: red }</style><p>a < b</p>",
            "<textarea><b></textarea ></TEXTAREA>",
            "<!-- a --><!----><!--><!--->",
            "<!-- a --!> after",
            "<!-- a -- b ---> after",
            "<!-- a --> b --!>",
            "<p =\"a\">x</p><a b='x'=\"y>z\">",
            "<div title='a > b' data-x=\"c\">x</div>",
            "<script>let s = '</scripts>';</script >",
            "trailing <",
            "<img src=data:x alt=a>",
        ];

        let closers: Vec<_> = blocks.iter().map(|html| close_left_open(html)).collect();

        expect_that!(closers, each(eq("")));
    }

    #[gtest]
    fn closes_an_element_read_as_text() {
        let cases = [
            ("<p>Notes</p><textarea>draft", "</textarea>"),
            ("<TITLE>T", "</title>"),
            ("<style>b{color:red}</styl", "</style>"),
            ("<noscript>no", "</noscript>"),
            ("<xmp><b>", "</xmp>"),
            ("<script>let a = 1;", "</script>"),
            ("<iframe>", "</iframe>"),
            ("<textarea>a</textarea><textarea>b", "</textarea>"),
            ("<textarea/>", "</textarea>"),
        ];

        for (html, closer) in cases {
            expect_that!(close_left_open(html), eq(closer), "{html}");
        }
    }

    #[gtest]
    fn closes_a_comment() {
        let cases = ["<b>x</b><!-- note", "<!--", "<!-- a -", "<!-- a --", "<!-- a --!"];

        for html in cases {
            expect_that!(close_left_open(html), eq("-->"), "{html}");
        }
    }

    #[gtest]
    fn closes_a_tag() {
        let cases = [
            ("<div class=\"a", "\">"),
            ("<div class='a", "'>"),
            ("<div class=a", ">"),
            ("<div hidden", ">"),
            ("</div", ">"),
            ("</", ">"),
            ("<!doctype html", ">"),
            ("<textarea rows=3", "></textarea>"),
            ("<textarea>a</textarea", ">"),
            ("<textarea>a</textarea class=\"x", "\">"),
        ];

        for (html, closer) in cases {
            expect_that!(close_left_open(html), eq(closer), "{html}");
        }
    }

    #[gtest]
    fn scans_a_block_of_many_comments_in_linear_time() {
        let html = "<!---->".repeat(40_000) + "<!-- open";

        let closer = close_left_open(&html);

        expect_that!(closer, eq("-->"));
    }

    #[gtest]
    fn closes_nothing_after_plaintext() {
        let closer = close_left_open("<p>a</p><plaintext>raw");

        expect_that!(closer, eq(""));
    }
}
