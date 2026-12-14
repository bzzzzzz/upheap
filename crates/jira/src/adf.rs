//! Markdown to Atlassian Document Format (ADF), the JSON Jira Cloud stores descriptions and comments in, and back.
//!
//! [`adf_to_markdown`] reads what [`markdown_to_adf`] writes and what people type in Jira, and only has to read well
//! in Upheap: converting a text there and back is not guaranteed to give the same text.
//!
//! The conversion covers what an item's context holds: paragraphs, headings, lists, code, quotes, rules and the
//! marks strong, em, strike, code and link, kept to what ADF allows where blocks nest. Tables and task lists aren't parsed (the options leave them off), so
//! they come out as the plain text they are written as, which stays readable.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};

/// The ADF document of `markdown`: `{"type":"doc","version":1,"content":[…]}`. Empty input gives no content.
pub fn markdown_to_adf(markdown: &str) -> Value {
    let mut converter = Converter {
        stack: vec![Node::new(Kind::Doc, false)],
        marks: Vec::new(),
    };
    for event in Parser::new_ext(markdown, Options::ENABLE_STRIKETHROUGH) {
        converter.handle(event);
    }
    converter.finish()
}

enum Kind {
    Doc,
    Paragraph,
    Heading(u8),
    BlockQuote,
    /// With its language, when the fence names one.
    CodeBlock(Option<String>),
    BulletList,
    /// With the number it starts at.
    OrderedList(u64),
    ListItem,
}

struct Node {
    kind: Kind,
    content: Vec<Value>,
    /// The text of a code block, which arrives in pieces.
    code: String,
    /// A paragraph made for inline content that markdown leaves bare (a tight list item, an HTML block).
    implicit: bool,
}

impl Node {
    fn new(kind: Kind, implicit: bool) -> Self {
        Self {
            kind,
            content: Vec::new(),
            code: String::new(),
            implicit,
        }
    }

    fn into_value(mut self) -> Value {
        match self.kind {
            Kind::Doc => json!({ "type": "doc", "version": 1, "content": self.content }),
            Kind::Paragraph => json!({ "type": "paragraph", "content": self.content }),
            Kind::Heading(level) => json!({ "type": "heading", "attrs": { "level": level }, "content": self.content }),
            Kind::BlockQuote => {
                // A quote holds at least one block, as a list item does.
                if self.content.is_empty() {
                    self.content.push(json!({ "type": "paragraph", "content": [] }));
                }
                json!({ "type": "blockquote", "content": self.content })
            }
            Kind::CodeBlock(language) => {
                let mut block = json!({ "type": "codeBlock" });
                if let Some(language) = language {
                    block["attrs"] = json!({ "language": language });
                }
                let code = self.code.strip_suffix('\n').unwrap_or(&self.code);
                if !code.is_empty() {
                    block["content"] = json!([{ "type": "text", "text": code }]);
                }
                block
            }
            Kind::BulletList => json!({ "type": "bulletList", "content": self.content }),
            Kind::OrderedList(start) => {
                json!({ "type": "orderedList", "attrs": { "order": start }, "content": self.content })
            }
            Kind::ListItem => {
                // A list item holds at least one block.
                if self.content.is_empty() {
                    self.content.push(json!({ "type": "paragraph", "content": [] }));
                }
                json!({ "type": "listItem", "content": self.content })
            }
        }
    }
}

struct Converter {
    stack: Vec<Node>,
    /// The inline marks around the text being read, outermost first.
    marks: Vec<Value>,
}

impl Converter {
    fn handle(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(code) => self.push_text(&code, vec![json!({ "type": "code" })]),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => {
                self.open_paragraph_if_bare();
                self.push_inline(json!({ "type": "hardBreak" }));
            }
            Event::Html(html) => {
                self.open_paragraph_if_bare();
                if self.top().content.last().is_some() {
                    self.push_inline(json!({ "type": "hardBreak" }));
                }
                self.push_text(html.trim_end_matches('\n'), self.marks.clone());
            }
            Event::InlineHtml(html) => self.text(&html),
            Event::Rule => {
                self.close_implicit_paragraph();
                self.push_block(json!({ "type": "rule" }));
            }
            // Not enabled: footnotes, math, task lists.
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        let kind = match tag {
            Tag::Paragraph => Kind::Paragraph,
            Tag::Heading { level, .. } => Kind::Heading(level as u8),
            Tag::BlockQuote(_) => Kind::BlockQuote,
            Tag::CodeBlock(CodeBlockKind::Fenced(info)) => {
                let language = info.split_whitespace().next().map(str::to_owned);
                Kind::CodeBlock(language)
            }
            Tag::CodeBlock(CodeBlockKind::Indented) => Kind::CodeBlock(None),
            Tag::List(Some(start)) => Kind::OrderedList(start),
            Tag::List(None) => Kind::BulletList,
            Tag::Item => Kind::ListItem,
            Tag::Emphasis => return self.marks.push(json!({ "type": "em" })),
            Tag::Strong => return self.marks.push(json!({ "type": "strong" })),
            Tag::Strikethrough => return self.marks.push(json!({ "type": "strike" })),
            // An image is its alt text, linked to the picture, unless it is in a link already: that link, the page, stays.
            Tag::Image { .. } if self.marks.iter().any(|mark| mark["type"] == "link") => {
                return self.marks.push(json!({ "type": "skip" }));
            }
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                return self
                    .marks
                    .push(json!({ "type": "link", "attrs": { "href": dest_url.as_ref() } }));
            }
            Tag::HtmlBlock => return self.close_implicit_paragraph(),
            // Not enabled: tables, footnotes, definition lists, metadata.
            _ => return,
        };
        self.close_implicit_paragraph();
        self.stack.push(Node::new(kind, false));
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::CodeBlock
            | TagEnd::List(_)
            | TagEnd::Item => {
                self.close_implicit_paragraph();
                if let Some(node) = self.stack.pop() {
                    self.push_block(node.into_value());
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image => {
                self.marks.pop();
            }
            TagEnd::HtmlBlock => self.close_implicit_paragraph(),
            _ => {}
        }
    }

    fn finish(mut self) -> Value {
        self.close_implicit_paragraph();
        self.stack.pop().map_or_else(
            || json!({ "type": "doc", "version": 1, "content": [] }),
            Node::into_value,
        )
    }

    fn top(&mut self) -> &mut Node {
        // The document is at the bottom of the stack and only `end` pops, once per start it pushed.
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    fn text(&mut self, text: &str) {
        if let Kind::CodeBlock(_) = self.top().kind {
            self.top().code.push_str(text);
            return;
        }
        self.push_text(text, self.marks.clone());
    }

    /// Adds `text` with `marks` to the paragraph being read, which `code` alone narrows to one mark.
    fn push_text(&mut self, text: &str, marks: Vec<Value>) {
        if text.is_empty() {
            return;
        }
        self.open_paragraph_if_bare();
        let marks: Vec<Value> = marks.into_iter().filter(|mark| mark["type"] != "skip").collect();
        let marks = if marks.iter().any(|mark| mark["type"] == "code") {
            vec![json!({ "type": "code" })]
        } else {
            one_of_each(marks)
        };
        let mut node = json!({ "type": "text", "text": text });
        if !marks.is_empty() {
            node["marks"] = Value::Array(marks);
        }
        // The parser splits a run of text at an escape or an entity: text next to text with the same marks is one
        // node, so it reads back as one run (`**a\*b**` as `**a*b**`, not `**a****\*b**`).
        if let Some(last) = self.top().content.last_mut()
            && last["type"] == "text"
            && last.get("marks") == node.get("marks")
            && let Some(joined) = last["text"].as_str().map(|before| format!("{before}{text}"))
        {
            last["text"] = Value::String(joined);
            return;
        }
        self.push_inline(node);
    }

    fn push_inline(&mut self, node: Value) {
        self.top().content.push(node);
    }

    /// Inline content directly in a document, a quote or a list item goes in a paragraph of its own.
    fn open_paragraph_if_bare(&mut self) {
        if matches!(self.top().kind, Kind::Doc | Kind::BlockQuote | Kind::ListItem) {
            self.stack.push(Node::new(Kind::Paragraph, true));
        }
    }

    fn close_implicit_paragraph(&mut self) {
        if self.top().implicit
            && let Some(node) = self.stack.pop()
        {
            self.push_block(node.into_value());
        }
    }

    /// Adds `block` to the node being read. A list item and a quote take only paragraphs, lists and code blocks, so
    /// there a heading becomes a paragraph in bold, a quote (a nested one, or one in a list item) is flattened into
    /// its blocks, and a rule is dropped.
    fn push_block(&mut self, block: Value) {
        let top = self.top();
        if !matches!(top.kind, Kind::ListItem | Kind::BlockQuote) {
            top.content.push(block);
            return;
        }
        match block["type"].as_str() {
            Some("rule") => {}
            Some("blockquote") => {
                if let Some(Value::Array(blocks)) = block.get("content") {
                    top.content.extend(blocks.iter().cloned());
                }
            }
            Some("heading") => {
                let text = block["content"].as_array().map_or_else(Vec::new, |nodes| {
                    nodes.iter().map(|node| strongly(node.clone())).collect()
                });
                top.content.push(json!({ "type": "paragraph", "content": text }));
            }
            Some("bulletList" | "orderedList") => {
                // A list item starts with a paragraph, so a list that opens one has an empty one before it.
                if matches!(top.kind, Kind::ListItem) && top.content.is_empty() {
                    top.content.push(json!({ "type": "paragraph", "content": [] }));
                }
                top.content.push(block);
            }
            _ => top.content.push(block),
        }
    }
}

/// `node` with the strong mark added, when it is text that can take it: text in code takes no other mark.
fn strongly(mut node: Value) -> Value {
    if node["type"] != "text" {
        return node;
    }
    let mut marks = node["marks"].as_array().cloned().unwrap_or_default();
    if marks
        .iter()
        .any(|mark| mark["type"] == "code" || mark["type"] == "strong")
    {
        return node;
    }
    marks.push(json!({ "type": "strong" }));
    node["marks"] = Value::Array(marks);
    node
}

/// `marks` with one mark of each type, the innermost (the last): ADF refuses two of a type on one text node, as a
/// two links, which the nesting of a link in a link would give.
fn one_of_each(marks: Vec<Value>) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for mark in marks.into_iter().rev() {
        if !kept.iter().any(|other| other["type"] == mark["type"]) {
            kept.push(mark);
        }
    }
    kept.reverse();
    kept
}

/// The Markdown of an ADF document: its blocks separated by a blank line. Covers paragraphs, headings, the marks
/// strong, em, code, strike and link, hard breaks, lists, code blocks, quotes, rules, mentions, emoji and inline
/// cards. A node it doesn't know is read as its content, or as nothing when it has none.
pub fn adf_to_markdown(doc: &Value) -> String {
    blocks(children(doc))
}

fn children(node: &Value) -> &[Value] {
    node["content"].as_array().map_or(&[], Vec::as_slice)
}

fn node_type(node: &Value) -> &str {
    node["type"].as_str().unwrap_or_default()
}

fn is_inline(node: &Value) -> bool {
    matches!(
        node_type(node),
        "text" | "hardBreak" | "mention" | "emoji" | "inlineCard"
    )
}

/// `nodes` as blocks, the empty ones left out, separated by a blank line.
fn blocks(nodes: &[Value]) -> String {
    let rendered: Vec<String> = nodes.iter().map(block).filter(|text| !text.is_empty()).collect();
    rendered.join("\n\n")
}

fn inlines(nodes: &[Value]) -> String {
    nodes.iter().map(inline).collect()
}

fn block(node: &Value) -> String {
    match node_type(node) {
        "paragraph" => inlines(children(node)),
        "heading" => {
            let level = node["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 6);
            format!("{} {}", "#".repeat(level as usize), inlines(children(node)))
        }
        "bulletList" => children(node)
            .iter()
            .map(|item| list_item(item, "- "))
            .collect::<Vec<_>>()
            .join("\n"),
        "orderedList" => {
            let start = node["attrs"]["order"].as_u64().unwrap_or(1);
            children(node)
                .iter()
                .zip(start..)
                .map(|(item, number)| list_item(item, &format!("{number}. ")))
                .collect::<Vec<_>>()
                .join("\n")
        }
        "codeBlock" => {
            let code: String = children(node).iter().filter_map(|part| part["text"].as_str()).collect();
            let fence = "`".repeat(longest_run(&code, '`').max(2) + 1);
            let language = node["attrs"]["language"].as_str().unwrap_or_default();
            format!("{fence}{language}\n{code}\n{fence}")
        }
        "blockquote" => blocks(children(node))
            .lines()
            .map(|line| {
                if line.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "rule" => "---".to_owned(),
        _ if is_inline(node) => inline(node),
        _ => {
            let content = children(node);
            if content.iter().all(is_inline) {
                inlines(content)
            } else {
                blocks(content)
            }
        }
    }
}

/// A list item after `marker`, its other lines indented to sit under the first.
fn list_item(item: &Value, marker: &str) -> String {
    let body = children(item)
        .iter()
        .map(block)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let indent = " ".repeat(marker.len());
    let mut lines = body.lines();
    let first = lines.next().unwrap_or_default();
    let rest: String = lines
        .map(|line| {
            if line.is_empty() {
                "\n".to_owned()
            } else {
                format!("\n{indent}{line}")
            }
        })
        .collect();
    format!("{marker}{first}{rest}")
}

fn inline(node: &Value) -> String {
    match node_type(node) {
        "text" => marked_text(node),
        "hardBreak" => "  \n".to_owned(),
        "mention" => {
            let name = node["attrs"]["text"].as_str().unwrap_or_default();
            format!("@{}", name.trim_start_matches('@'))
        }
        "emoji" => node["attrs"]["text"]
            .as_str()
            .or_else(|| node["attrs"]["shortName"].as_str())
            .unwrap_or_default()
            .to_owned(),
        "inlineCard" => node["attrs"]["url"].as_str().unwrap_or_default().to_owned(),
        _ => inlines(children(node)),
    }
}

/// The text of a text node inside its marks. Space at either end stays outside them, where Markdown needs it.
fn marked_text(node: &Value) -> String {
    let text = node["text"].as_str().unwrap_or_default();
    let marks = node["marks"].as_array().map_or(&[][..], Vec::as_slice);
    let has = |kind: &str| marks.iter().any(|mark| node_type(mark) == kind);
    let core = text.trim();
    if core.is_empty() {
        return text.to_owned();
    }
    let lead = &text[..text.len() - text.trim_start().len()];
    let trail = &text[text.trim_end().len()..];
    let mut out = core.to_owned();
    if has("code") {
        let fence = "`".repeat(longest_run(&out, '`') + 1);
        let pad = if out.starts_with('`') || out.ends_with('`') {
            " "
        } else {
            ""
        };
        out = format!("{fence}{pad}{out}{pad}{fence}");
    }
    for (kind, wrap) in [("em", "*"), ("strong", "**"), ("strike", "~~")] {
        if has(kind) {
            out = format!("{wrap}{out}{wrap}");
        }
    }
    if let Some(href) = marks
        .iter()
        .find(|mark| node_type(mark) == "link")
        .and_then(|mark| mark["attrs"]["href"].as_str())
    {
        out = format!("[{out}]({href})");
    }
    format!("{lead}{out}{trail}")
}

/// The length of the longest run of `c` in `text`.
fn longest_run(text: &str, c: char) -> usize {
    let (mut longest, mut run) = (0, 0);
    for ch in text.chars() {
        run = if ch == c { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    longest
}
