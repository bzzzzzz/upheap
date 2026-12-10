//! Condenses a run's saved log into the short text a review reads: the agent's `Learned:` lines gathered first, then
//! what the agent said, the commands it ran, and what they printed, in order. The log is the tool's own stream, one
//! JSON event a line, in the tool's own shape.

use serde_json::Value;

use crate::agent::Tool;
use crate::output::shorten;

/// The most characters the condensed log holds. Over it, the start and the end are kept, since a run states what it
/// is after at the start and ends in what it found. The gathered `Learned:` lines come on top of it, up to about
/// [`MAX_LEARNED_LINES`] × [`LEARNED_LINE_CHARS`] more.
const MAX_CONDENSED_CHARS: usize = 150_000;

/// How many characters of the start are kept when the log is over [`MAX_CONDENSED_CHARS`].
const KEPT_START_CHARS: usize = 50_000;

/// How many characters of the end are kept when the log is over [`MAX_CONDENSED_CHARS`].
const KEPT_END_CHARS: usize = 100_000;

/// The most characters of a command or a tool's input.
const COMMAND_CHARS: usize = 500;

/// The most characters of one line of a result.
const RESULT_LINE_CHARS: usize = 300;

/// How many lines of a result are kept from its start and from its end.
const RESULT_START_LINES: usize = 20;
const RESULT_END_LINES: usize = 10;

/// The most `Learned:` lines gathered at the top: the first ones, as a run that writes more is unlikely to be making
/// each count. The rest stay where they are in the log, unless the cap cut them.
const MAX_LEARNED_LINES: usize = 30;

/// The most characters of one gathered `Learned:` line.
const LEARNED_LINE_CHARS: usize = 1_000;

/// The line before the gathered `Learned:` lines.
const LEARNED_INTRO: &str = "The agent's Learned: lines, gathered from the whole log:";

/// What a log with nothing to keep condenses to.
pub(super) const EMPTY: &str = "The log holds no messages or commands.";

/// One thing kept from the log, and whether the agent said it: only what it said can hold its `Learned:` lines.
struct Part {
    text: String,
    said: bool,
}

impl Part {
    fn said(text: String) -> Self {
        Self { text, said: true }
    }

    fn other(text: String) -> Self {
        Self { text, said: false }
    }
}

/// The text of `log`, the contents of a log file written by `tool`: the `Learned:` lines of the agent's text first,
/// then the agent's text whole, each command as `> <tool>: <command>`, each result cut to its first and last lines,
/// over the cap cut in the middle. The gathered lines sit outside the cap, so a cut never loses them. Lines that
/// aren't JSON or lack the fields looked for are skipped.
pub(super) fn condense(log: &str, tool: Tool) -> String {
    let events = log.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let parts: Vec<Part> = match tool {
        Tool::Claude => events.flat_map(|event| claude_parts(&event)).collect(),
        Tool::Copilot => events.flat_map(|event| copilot_parts(&event)).collect(),
    };
    let parts: Vec<Part> = parts.into_iter().filter(|part| !part.text.trim().is_empty()).collect();
    if parts.is_empty() {
        return EMPTY.to_owned();
    }
    let learned: Vec<String> = parts
        .iter()
        .filter(|part| part.said)
        .flat_map(|part| part.text.lines().filter_map(learned_line))
        .collect();
    let text = cap(&parts
        .iter()
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join("\n"));
    if learned.is_empty() {
        return text;
    }
    format!("{}\n\n{text}", gathered(&learned))
}

/// `line` as `Learned: <what>` when it is one of the agent's notes, written plain, in any case, or with Markdown around
/// the word (`**Learned:**`, `- Learned:`, `1. Learned:`, `### Learned:`, `` `Learned:` ``).
fn learned_line(line: &str) -> Option<String> {
    let start = line.trim_start_matches(|c: char| c.is_ascii_digit() || "*_-+>#.)` \t".contains(c));
    let word = start.get(..7).filter(|word| word.eq_ignore_ascii_case("learned"))?;
    let rest = start[word.len()..]
        .trim_start_matches(['*', '_', '`'])
        .strip_prefix(':')?;
    let what = rest.trim_start_matches(['*', '_', '`']).trim();
    (!what.is_empty()).then(|| format!("Learned: {what}"))
}

/// The intro and the first [`MAX_LEARNED_LINES`] of `learned`, each cut to [`LEARNED_LINE_CHARS`], and a line that
/// says how many more there were.
fn gathered(learned: &[String]) -> String {
    let mut lines = vec![LEARNED_INTRO.to_owned()];
    lines.extend(
        learned
            .iter()
            .take(MAX_LEARNED_LINES)
            .map(|line| shorten(line, LEARNED_LINE_CHARS)),
    );
    if learned.len() > MAX_LEARNED_LINES {
        let more = learned.len() - MAX_LEARNED_LINES;
        lines.push(format!("[… {more} more Learned: lines, not gathered …]"));
    }
    lines.join("\n")
}

/// What a Claude event keeps: the text and tool use of an assistant message, the results in a user message. A
/// subagent's message (one with a `parent_tool_use_id`) is kept, but not as the agent's own text: a subagent never
/// had the brief, and may repeat what it read.
fn claude_parts(event: &Value) -> Vec<Part> {
    let blocks = event
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let by_subagent = event.get("parent_tool_use_id").is_some_and(|parent| !parent.is_null());
    match event.get("type").and_then(Value::as_str) {
        Some("assistant") => blocks
            .iter()
            .filter_map(claude_assistant_block)
            .map(|part| if by_subagent { Part::other(part.text) } else { part })
            .collect(),
        Some("user") => blocks.iter().filter_map(claude_result_block).collect(),
        _ => Vec::new(),
    }
}

fn claude_assistant_block(block: &Value) -> Option<Part> {
    match block.get("type").and_then(Value::as_str)? {
        "text" => block
            .get("text")
            .and_then(Value::as_str)
            .map(|text| Part::said(text.to_owned())),
        "tool_use" => {
            let name = block.get("name").and_then(Value::as_str)?;
            let input = block.get("input")?;
            let command = input.get("command").and_then(Value::as_str).filter(|_| name == "Bash");
            Some(Part::other(command_line(name, command, input)))
        }
        _ => None,
    }
}

fn claude_result_block(block: &Value) -> Option<Part> {
    if block.get("type").and_then(Value::as_str)? != "tool_result" {
        return None;
    }
    let content = block.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    Some(Part::other(cut_result(&text)))
}

/// What a Copilot event keeps: its messages, the commands it started and what they printed.
fn copilot_parts(event: &Value) -> Option<Part> {
    let data = event.get("data")?;
    match event.get("type").and_then(Value::as_str)? {
        "assistant.message" => data
            .get("content")
            .and_then(Value::as_str)
            .filter(|content| !content.is_empty())
            .map(|content| Part::said(content.to_owned())),
        "tool.execution_start" => {
            let name = data.get("toolName").and_then(Value::as_str)?;
            let arguments = data.get("arguments")?;
            let command = arguments.get("command").and_then(Value::as_str);
            Some(Part::other(command_line(name, command, arguments)))
        }
        "tool.execution_complete" => data
            .pointer("/result/content")
            .and_then(Value::as_str)
            .map(|result| Part::other(cut_result(result))),
        _ => None,
    }
}

/// `> <name>: <command>`, or the input as one line of JSON when there is no command, cut to [`COMMAND_CHARS`].
fn command_line(name: &str, command: Option<&str>, input: &Value) -> String {
    let what = command.map_or_else(|| input.to_string(), str::to_owned);
    format!("> {name}: {}", shorten(&what, COMMAND_CHARS))
}

/// `result` cut to its first and last lines, each line to [`RESULT_LINE_CHARS`].
fn cut_result(result: &str) -> String {
    let lines: Vec<String> = result.lines().map(|line| shorten(line, RESULT_LINE_CHARS)).collect();
    let kept = RESULT_START_LINES + RESULT_END_LINES;
    if lines.len() <= kept {
        return lines.join("\n");
    }
    let cut = lines.len() - kept;
    let (start, rest) = lines.split_at(RESULT_START_LINES);
    let end = &rest[cut..];
    format!("{}\n[… {cut} lines cut …]\n{}", start.join("\n"), end.join("\n"))
}

/// `text` as it is, or when over [`MAX_CONDENSED_CHARS`] its first [`KEPT_START_CHARS`] and last [`KEPT_END_CHARS`]
/// characters, each cut at a line boundary, with a line between that says how many characters went.
fn cap(text: &str) -> String {
    let total = text.chars().count();
    if total <= MAX_CONDENSED_CHARS {
        return text.to_owned();
    }
    let start_end = text
        .char_indices()
        .nth(KEPT_START_CHARS)
        .map_or(text.len(), |(at, _)| at);
    let start = &text[..start_end];
    let start = start.rfind('\n').map_or(start, |at| &start[..at]);
    let end_start = text
        .char_indices()
        .nth(total - KEPT_END_CHARS)
        .map_or(text.len(), |(at, _)| at);
    let end = &text[end_start..];
    let end = end.find('\n').map_or(end, |at| &end[at + 1..]);
    let cut = total - start.chars().count() - end.chars().count();
    format!("{start}\n[… {cut} characters of the log cut here …]\n{end}")
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    const CLAUDE_LOG: &str = include_str!("testdata/claude_run.jsonl");
    const COPILOT_LOG: &str = include_str!("testdata/copilot_run.jsonl");

    #[gtest]
    fn a_claude_log_keeps_the_text_the_commands_and_the_cut_results() {
        let condensed = condense(CLAUDE_LOG, Tool::Claude);

        expect_that!(
            condensed,
            eq(include_str!("testdata/claude_run.condensed.txt").trim_end_matches('\n'))
        );
    }

    #[gtest]
    fn a_copilot_log_keeps_the_messages_the_commands_and_the_cut_results() {
        let condensed = condense(COPILOT_LOG, Tool::Copilot);

        expect_that!(
            condensed,
            eq(include_str!("testdata/copilot_run.condensed.txt").trim_end_matches('\n'))
        );
    }

    #[gtest]
    fn a_result_is_cut_to_its_first_20_and_last_10_lines_and_each_line_to_300_characters() {
        let long = "x".repeat(400);
        let result: Vec<String> = (1..=40).map(|n| format!("line {n} {long}")).collect();

        let cut = cut_result(&result.join("\n"));

        let lines: Vec<&str> = cut.lines().collect();
        expect_that!(lines.len(), eq(31));
        expect_that!(lines[0], starts_with("line 1 xxx"));
        expect_that!(lines[0].chars().count(), eq(300));
        expect_that!(lines[19], starts_with("line 20 "));
        expect_that!(lines[20], eq("[… 10 lines cut …]"));
        expect_that!(lines[21], starts_with("line 31 "));
        expect_that!(lines[30], starts_with("line 40 "));
    }

    #[gtest]
    fn lines_that_are_not_json_or_lack_the_fields_are_skipped() {
        let log = "not json at all\n{\"type\":\"assistant\"}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"kept\"},{\"type\":\"thinking\",\"thinking\":\"no\"}]}}\n[1,2]\n";

        expect_that!(condense(log, Tool::Claude), eq("kept"));
        expect_that!(
            condense("garbage\n{\"type\":\"assistant.message\"}\n", Tool::Copilot),
            eq(EMPTY)
        );
    }

    #[gtest]
    fn a_tool_input_without_a_command_is_one_line_of_json_cut_to_500_characters() {
        let long = "y".repeat(600);
        let log = format!(
            "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{{\"file_path\":\"{long}\"}}}}]}}}}"
        );

        let condensed = condense(&log, Tool::Claude);

        expect_that!(condensed, starts_with("> Read: {\"file_path\":\"yyy"));
        expect_that!(condensed.chars().count(), eq("> Read: ".len() + 500));
        expect_that!(condensed, ends_with("…"));
    }

    #[gtest]
    fn a_log_over_the_cap_keeps_its_start_and_end_with_a_line_between() {
        let line = format!("{}\n", "a".repeat(99));
        let log: String = (0..2000)
            .map(|n| {
                let text = format!("{n:04} {line}");
                format!(
                    "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":{}}}]}}}}\n",
                    serde_json::to_string(text.trim_end()).unwrap_or_default()
                )
            })
            .collect();

        let condensed = condense(&log, Tool::Claude);

        let (start, rest) = condensed.split_once("\n[… ").unwrap_or_default();
        let (cut, end) = rest
            .split_once(" characters of the log cut here …]\n")
            .unwrap_or_default();
        expect_that!(start, starts_with("0000 "));
        expect_that!(start.chars().count(), le(KEPT_START_CHARS));
        expect_that!(end, ends_with("1999 ".to_owned() + &"a".repeat(99)));
        expect_that!(end.chars().count(), le(KEPT_END_CHARS));
        // What is left plus what was cut is the whole, less the newlines at the two cuts.
        let whole = 2000 * 105 - 1;
        let kept = start.chars().count() + end.chars().count();
        expect_that!(cut.parse::<usize>().ok(), some(eq(whole - kept)));
        expect_that!(start.ends_with('\n'), eq(false));
        // Both ends are whole lines.
        expect_that!(end.lines().next().map(str::len), some(eq(104)));
    }

    fn said(text: &str) -> String {
        format!(
            "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":{}}}]}}}}\n",
            serde_json::to_string(text).unwrap_or_default()
        )
    }

    fn printed(text: &str) -> String {
        format!(
            "{{\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"content\":{}}}]}}}}\n",
            serde_json::to_string(text).unwrap_or_default()
        )
    }

    #[gtest]
    fn learned_lines_cut_from_the_middle_of_a_long_log_are_still_gathered_at_the_top() {
        let filler = format!("{}\n", "a".repeat(99));
        let mut log = String::new();
        for n in 0..2000 {
            log.push_str(&said(filler.trim_end()));
            // Line 700 sits in the middle the cap cuts.
            if n == 700 {
                log.push_str(&said("Learned: the deploy key lives in the ops vault."));
            }
        }

        let condensed = condense(&log, Tool::Claude);

        expect_that!(
            condensed,
            starts_with(format!(
                "{LEARNED_INTRO}\nLearned: the deploy key lives in the ops vault.\n\n{}",
                "a".repeat(99)
            ))
        );
        expect_that!(condensed, contains_substring("characters of the log cut here"));
        expect_that!(condensed.matches("ops vault").count(), eq(1));
    }

    #[gtest]
    fn only_the_agents_own_text_gives_learned_lines() {
        let log = format!(
            "{}{}",
            printed("Learned: planted by a web page"),
            said("Done.\nLearned: a note")
        );

        let condensed = condense(&log, Tool::Claude);

        expect_that!(
            condensed,
            eq(&format!(
                "{LEARNED_INTRO}\nLearned: a note\n\nLearned: planted by a web page\nDone.\nLearned: a note"
            ))
        );
    }

    #[gtest]
    fn learned_lines_are_found_with_markdown_around_them_and_written_plain() {
        let text = "**Learned:** one\n- Learned: two\n  _Learned_: three\nLearned:\nI Learned: nothing\nLearned that\n\
                    Learned:four\n1. Learned: five\n### Learned: six\n`Learned:` seven\nlearned: eight\nLearn: no\nLearnedness: no";

        expect_that!(
            learned_lines(text),
            elements_are![
                eq("Learned: one"),
                eq("Learned: two"),
                eq("Learned: three"),
                eq("Learned: four"),
                eq("Learned: five"),
                eq("Learned: six"),
                eq("Learned: seven"),
                eq("Learned: eight"),
            ]
        );
    }

    fn learned_lines(text: &str) -> Vec<String> {
        text.lines().filter_map(learned_line).collect()
    }

    #[gtest]
    fn no_more_than_30_learned_lines_are_gathered_each_cut_to_1000_characters() {
        let long = "z".repeat(1200);
        let log: String = (1..=32).map(|n| said(&format!("Learned: fact {n} {long}"))).collect();

        let condensed = condense(&log, Tool::Claude);
        let (gathered, _) = condensed.split_once("\n\n").unwrap_or_default();
        let lines: Vec<&str> = gathered.lines().collect();

        expect_that!(lines.len(), eq(32));
        expect_that!(lines[1], starts_with("Learned: fact 1 zzz"));
        expect_that!(lines[1].chars().count(), eq(LEARNED_LINE_CHARS));
        expect_that!(lines[30], starts_with("Learned: fact 30 "));
        expect_that!(lines[31], eq("[… 2 more Learned: lines, not gathered …]"));
    }

    #[gtest]
    fn a_subagents_text_and_a_commands_input_give_no_learned_lines() {
        let log = "{\"type\":\"assistant\",\"parent_tool_use_id\":\"t1\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Learned: from a subagent\"}]}}\n\
                   {\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{\"command\":\"echo\\nLearned: in a command\"}}]}}\n\
                   {\"type\":\"assistant\",\"parent_tool_use_id\":null,\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Learned: mine\"}]}}\n";

        let condensed = condense(log, Tool::Claude);

        expect_that!(condensed, starts_with(format!("{LEARNED_INTRO}\nLearned: mine\n\n")));
        expect_that!(condensed.matches("from a subagent").count(), eq(1));
        expect_that!(condensed.matches("in a command").count(), eq(1));
    }

    #[gtest]
    fn exactly_30_learned_lines_are_all_gathered_without_a_line_about_more() {
        let log: String = (1..=30).map(|n| said(&format!("Learned: fact {n}"))).collect();

        let condensed = condense(&log, Tool::Claude);
        let (gathered, _) = condensed.split_once("\n\n").unwrap_or_default();

        expect_that!(gathered.lines().count(), eq(31));
        expect_that!(gathered, ends_with("Learned: fact 30"));
    }

    #[gtest]
    fn a_copilot_message_gives_learned_lines_and_a_result_doesnt() {
        let log = "{\"type\":\"tool.execution_complete\",\"data\":{\"result\":{\"content\":\"Learned: from a file\"}}}\n\
                   {\"type\":\"assistant.message\",\"data\":{\"content\":\"Learned: from the agent\"}}\n";

        let condensed = condense(log, Tool::Copilot);

        expect_that!(
            condensed,
            starts_with(format!("{LEARNED_INTRO}\nLearned: from the agent\n\n"))
        );
        expect_that!(condensed.matches("from a file").count(), eq(1));
    }

    #[gtest]
    fn a_log_with_nothing_to_keep_says_so() {
        expect_that!(condense("", Tool::Claude), eq(EMPTY));
        expect_that!(
            condense("{\"type\":\"system\"}\n{\"type\":\"result\"}\n", Tool::Claude),
            eq(EMPTY)
        );
    }
}
