//! Markdown to ADF: each supported construct, then nesting and the one mark rule that bites.

use googletest::prelude::*;
use jira::{adf_to_markdown, markdown_to_adf};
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
                text("one two"),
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
            "text split at an escape is one node with its marks",
            "**Ann \\*\\*x** and \\[b\\]",
            doc(json!([paragraph(json!([
                marked("Ann **x", json!([{ "type": "strong" }])),
                text(" and [b]"),
            ]))])),
        ),
        (
            "raw HTML is its source as text",
            "a <b>c</b>\n\n<div>x</div>",
            doc(json!([
                paragraph(json!([text("a <b>c</b>")])),
                paragraph(json!([text("<div>x</div>")])),
            ])),
        ),
        (
            "a table stays plain text",
            "| a | b |\n|---|---|\n| 1 | 2 |",
            doc(json!([paragraph(json!([text("| a | b | |---|---| | 1 | 2 |")]))])),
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

#[gtest]
fn reads_each_node_and_mark_as_markdown() {
    let link = json!([{ "type": "link", "attrs": { "href": "https://example.com/x" } }]);
    let cases = [
        ("no content", doc(json!([])), ""),
        (
            "paragraphs are separated by a blank line",
            doc(json!([
                paragraph(json!([text("one")])),
                paragraph(json!([text("two")]))
            ])),
            "one\n\ntwo",
        ),
        (
            "a heading",
            doc(json!([{ "type": "heading", "attrs": { "level": 2 }, "content": [text("Plan")] }])),
            "## Plan",
        ),
        (
            "strong, em, strike, code and a link",
            doc(json!([paragraph(json!([
                marked("a", json!([{ "type": "strong" }])),
                text(" "),
                marked("b", json!([{ "type": "em" }])),
                text(" "),
                marked("c", json!([{ "type": "strike" }])),
                text(" "),
                marked("d", json!([{ "type": "code" }])),
                text(" "),
                marked("e", link),
            ]))])),
            "**a** *b* ~~c~~ `d` [e](https://example.com/x)",
        ),
        (
            "space inside a mark moves outside it",
            doc(json!([paragraph(json!([
                marked("bold ", json!([{ "type": "strong" }])),
                text("x")
            ]))])),
            "**bold** x",
        ),
        (
            "a hard break",
            doc(json!([paragraph(
                json!([text("a"), { "type": "hardBreak" }, text("b")])
            )])),
            "a  \nb",
        ),
        (
            "a bullet list and an ordered list from 3",
            doc(json!([
                { "type": "bulletList", "content": [
                    { "type": "listItem", "content": [paragraph(json!([text("a")]))] },
                    { "type": "listItem", "content": [paragraph(json!([text("b")]))] },
                ] },
                { "type": "orderedList", "attrs": { "order": 3 }, "content": [
                    { "type": "listItem", "content": [paragraph(json!([text("c")]))] },
                ] },
            ])),
            "- a\n- b\n\n3. c",
        ),
        (
            "a nested list is indented under its item",
            doc(
                json!([{ "type": "bulletList", "content": [{ "type": "listItem", "content": [
                paragraph(json!([text("a")])),
                { "type": "bulletList", "content": [
                    { "type": "listItem", "content": [paragraph(json!([text("b")]))] },
                ] },
            ] }] }]),
            ),
            "- a\n  - b",
        ),
        (
            "a code block with its language",
            doc(json!([{
                "type": "codeBlock",
                "attrs": { "language": "rust" },
                "content": [text("fn main() {}")],
            }])),
            "```rust\nfn main() {}\n```",
        ),
        (
            "a block quote and a rule",
            doc(json!([
                { "type": "blockquote", "content": [paragraph(json!([text("a")])), paragraph(json!([text("b")]))] },
                { "type": "rule" },
            ])),
            "> a\n>\n> b\n\n---",
        ),
        (
            "a mention, an emoji and an inline card",
            doc(json!([paragraph(json!([
                { "type": "mention", "attrs": { "text": "@Ada" } },
                text(" "),
                { "type": "mention", "attrs": { "text": "Bob" } },
                text(" "),
                { "type": "emoji", "attrs": { "shortName": ":tada:", "text": "🎉" } },
                { "type": "emoji", "attrs": { "shortName": ":smile:" } },
                text(" "),
                { "type": "inlineCard", "attrs": { "url": "https://example.com/c" } },
            ]))])),
            "@Ada @Bob 🎉:smile: https://example.com/c",
        ),
        (
            "an unknown node is its content, or nothing",
            doc(json!([
                { "type": "panel", "content": [paragraph(json!([text("inside")]))] },
                { "type": "mediaSingle" },
            ])),
            "inside",
        ),
    ];
    for (name, adf, expected) in cases {
        expect_that!(adf_to_markdown(&adf), eq(expected), "{name}");
    }
}

#[gtest]
fn reads_back_what_markdown_to_adf_writes() {
    let markdown = "# Title\n\nSome **bold** and `code`.\n\n- one\n- two\n\n> quoted";

    expect_that!(adf_to_markdown(&markdown_to_adf(markdown)), eq(markdown));
}
