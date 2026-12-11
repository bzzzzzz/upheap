//! Markdown to ADF: each supported construct, then nesting and the one mark rule that bites.

use googletest::prelude::*;
use jira::markdown_to_adf;
use serde_json::{Value, json};

fn doc(content: Value) -> Value {
    json!({ "type": "doc", "version": 1, "content": content })
}

fn text(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn marked(text: &str, marks: Value) -> Value {
    json!({ "type": "text", "text": text, "marks": marks })
}

fn paragraph(content: Value) -> Value {
    json!({ "type": "paragraph", "content": content })
}

#[gtest]
fn converts_each_supported_construct() {
    let cases = [
        ("empty input", "", doc(json!([]))),
        ("a paragraph", "Hello", doc(json!([paragraph(json!([text("Hello")]))]))),
        (
            "a soft break is a space, a hard break a break",
            "one\ntwo  \nthree",
            doc(json!([paragraph(json!([
                text("one"),
                text(" "),
                text("two"),
                { "type": "hardBreak" },
                text("three"),
            ]))])),
        ),
        (
            "a heading",
            "### Plan",
            doc(json!([{ "type": "heading", "attrs": { "level": 3 }, "content": [text("Plan")] }])),
        ),
        (
            "strong, em, strike and a link",
            "**a** *b* ~~c~~ [d](https://example.com/x)",
            doc(json!([paragraph(json!([
                marked("a", json!([{ "type": "strong" }])),
                text(" "),
                marked("b", json!([{ "type": "em" }])),
                text(" "),
                marked("c", json!([{ "type": "strike" }])),
                text(" "),
                marked(
                    "d",
                    json!([{ "type": "link", "attrs": { "href": "https://example.com/x" } }])
                ),
            ]))])),
        ),
        (
            "an image in a link keeps the link, the page",
            "[![alt](https://example.com/i.png)](https://example.com/page)",
            doc(json!([paragraph(json!([marked(
                "alt",
                json!([{ "type": "link", "attrs": { "href": "https://example.com/page" } }])
            )]))])),
        ),
        (
            "a list item that opens with a list starts with an empty paragraph",
            "- - a",
            doc(json!([{ "type": "bulletList", "content": [{
                "type": "listItem",
                "content": [
                    paragraph(json!([])),
                    { "type": "bulletList", "content": [{
                        "type": "listItem",
                        "content": [paragraph(json!([text("a")]))],
                    }] },
                ],
            }] }])),
        ),
        (
            "an image is its alt text, linked",
            "![the chart](https://example.com/c.png)",
            doc(json!([paragraph(json!([marked(
                "the chart",
                json!([{ "type": "link", "attrs": { "href": "https://example.com/c.png" } }])
            )]))])),
        ),
        (
            "a fenced code block with its language",
            "```rust\nfn main() {}\n```",
            doc(json!([{
                "type": "codeBlock",
                "attrs": { "language": "rust" },
                "content": [text("fn main() {}")],
            }])),
        ),
        (
            "an empty fenced code block",
            "```\n```",
            doc(json!([{ "type": "codeBlock" }])),
        ),
        (
            "a block quote and a rule",
            "> quoted\n\n---",
            doc(json!([
                { "type": "blockquote", "content": [paragraph(json!([text("quoted")]))] },
                { "type": "rule" },
            ])),
        ),
        (
            "raw HTML is its source as text",
            "a <b>c</b>\n\n<div>x</div>",
            doc(json!([
                paragraph(json!([text("a "), text("<b>"), text("c"), text("</b>")])),
                paragraph(json!([text("<div>x</div>")])),
            ])),
        ),
        (
            "a table stays plain text",
            "| a | b |\n|---|---|\n| 1 | 2 |",
            doc(json!([paragraph(json!([
                text("| a | b |"),
                text(" "),
                text("|---|---|"),
                text(" "),
                text("| 1 | 2 |"),
            ]))])),
        ),
    ];
    for (name, markdown, expected) in cases {
        expect_that!(markdown_to_adf(markdown), eq(&expected), "{name}");
    }
}

#[gtest]
fn lists_hold_paragraphs_or_nested_lists() {
    let markdown = "- one\n- two\n  1. first\n  2. second\n\n3. third";

    let adf = markdown_to_adf(markdown);

    let item = |content: Value| json!({ "type": "listItem", "content": content });
    expect_that!(
        adf,
        eq(&doc(json!([
            {
                "type": "bulletList",
                "content": [
                    item(json!([paragraph(json!([text("one")]))])),
                    item(json!([
                        paragraph(json!([text("two")])),
                        {
                            "type": "orderedList",
                            "attrs": { "order": 1 },
                            "content": [
                                item(json!([paragraph(json!([text("first")]))])),
                                item(json!([paragraph(json!([text("second")]))])),
                            ],
                        },
                    ])),
                ],
            },
            {
                "type": "orderedList",
                "attrs": { "order": 3 },
                "content": [item(json!([paragraph(json!([text("third")]))]))],
            },
        ])))
    );
}

#[gtest]
fn inline_code_drops_the_other_marks() {
    let adf = markdown_to_adf("**bold `code` bold** and [`link`](https://example.com)");

    expect_that!(
        adf,
        eq(&doc(json!([paragraph(json!([
            marked("bold ", json!([{ "type": "strong" }])),
            marked("code", json!([{ "type": "code" }])),
            marked(" bold", json!([{ "type": "strong" }])),
            text(" and "),
            marked("link", json!([{ "type": "code" }])),
        ]))])))
    );
}

#[gtest]
fn list_items_and_quotes_keep_to_the_blocks_adf_allows_in_them() {
    let item = |content: Value| json!({ "type": "listItem", "content": content });
    let quote = |content: Value| json!({ "type": "blockquote", "content": content });
    let strong = |words: &str| paragraph(json!([marked(words, json!([{ "type": "strong" }]))]));
    let cases = [
        (
            "a heading in a list item is a bold paragraph",
            "- # Step",
            doc(json!([{ "type": "bulletList", "content": [item(json!([strong("Step")]))] }])),
        ),
        (
            "a heading in a quote is a bold paragraph",
            "> ## Note",
            doc(json!([quote(json!([strong("Note")]))])),
        ),
        (
            "a nested quote is flattened",
            "> > nested",
            doc(json!([quote(json!([paragraph(json!([text("nested")]))]))])),
        ),
        (
            "a rule in a quote is dropped",
            "> ---",
            doc(json!([quote(json!([paragraph(json!([]))]))])),
        ),
        (
            "a quote in a list item is flattened",
            "- > quote",
            doc(json!([{
                "type": "bulletList",
                "content": [item(json!([paragraph(json!([text("quote")]))]))],
            }])),
        ),
    ];
    for (name, markdown, expected) in cases {
        expect_that!(markdown_to_adf(markdown), eq(&expected), "{name}");
    }
}

#[gtest]
fn a_text_node_never_has_two_marks_of_a_type() {
    let adf = markdown_to_adf("[![alt](https://example.com/i.png)](https://example.com/page)");

    expect_that!(
        adf,
        eq(&doc(json!([paragraph(json!([marked(
            "alt",
            json!([{ "type": "link", "attrs": { "href": "https://example.com/page" } }])
        )]))])))
    );
}
