//! The check of a document's chart blocks: a fenced block whose info string starts with `chart` holds one JSON object
//! of data, and the web app draws it as a bar, line or pie chart from that data alone. Nothing in it runs, and it has
//! no colours or sizes. A chart that doesn't pass is refused when the version is published, so a broken chart never
//! reaches a reader and the app can draw every stored `chart` block without checking it again.

use pulldown_cmark::{Event, Parser};
use serde_json::{Map, Value};

use crate::ValidationError;
use crate::document::{Block, BlockKind};

const CHART_KEYS: [&str; 6] = ["type", "title", "x", "stacked", "series", "data"];
const SERIES_KEYS: [&str; 3] = ["field", "label", "unit"];
const TYPES: [&str; 3] = ["bar", "line", "pie"];
const MAX_SERIES: usize = 8;
const MAX_ROWS: usize = 1_000;
const MAX_SLICES: usize = 8;

/// Checks every chart block of `source`, which `blocks` were split from. Fails with
/// [`ValidationError::ChartInvalid`], one problem per bad chart, in source order, each naming the 1-based line of the
/// chart's opening fence.
pub(crate) fn check_charts(source: &str, blocks: &[Block]) -> Result<(), ValidationError> {
    let problems: Vec<String> = blocks
        .iter()
        .filter(|block| block.kind == BlockKind::Chart)
        .filter_map(|block| {
            let text = block.text(source)?;
            let problem = check_chart(&fence_content(text)).err()?;
            let line = source[..block.start].matches('\n').count() + 1;
            Some(format!("chart at line {line}: {problem}"))
        })
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(ValidationError::ChartInvalid { problems })
    }
}

/// The text between the fence lines of a fenced code block `text`.
fn fence_content(text: &str) -> String {
    Parser::new(text)
        .filter_map(|event| match event {
            Event::Text(content) => Some(content.into_string()),
            _ => None,
        })
        .collect()
}

/// The first problem of the chart in `content`, if it has one.
fn check_chart(content: &str) -> Result<(), String> {
    let value: Value = serde_json::from_str(content).map_err(|err| format!("not valid JSON: {err}"))?;
    let chart = value.as_object().ok_or("not a JSON object")?;
    if let Some(key) = unknown_key(chart, &CHART_KEYS) {
        return Err(format!("unknown key {key:?}"));
    }
    if let Some(Value::Array(series)) = chart.get("series") {
        for (index, entry) in series.iter().enumerate() {
            if let Some(key) = entry.as_object().and_then(|entry| unknown_key(entry, &SERIES_KEYS)) {
                return Err(format!("series {}: unknown key {key:?}", index + 1));
            }
        }
    }
    let kind = chart_type(chart)?;
    if let Some(title) = chart.get("title") {
        text_of(title, "title")?;
    }
    let x = text_of(chart.get("x").ok_or("x is missing")?, "x")?;
    let series = series_of(chart)?;
    let rows = chart
        .get("data")
        .ok_or("data is missing")?
        .as_array()
        .ok_or("data must be an array")?;
    if let Some(stacked) = chart.get("stacked") {
        if !stacked.is_boolean() {
            return Err("stacked must be true or false".to_owned());
        }
        if kind != "bar" {
            return Err("stacked is only for bar charts".to_owned());
        }
    }
    check_counts(kind, series.len(), rows.len())?;
    check_series(&series)?;
    check_rows(kind == "pie", x, &series, rows)
}

fn unknown_key<'a>(object: &'a Map<String, Value>, known: &[&str]) -> Option<&'a String> {
    object.keys().find(|key| !known.contains(&key.as_str()))
}

/// The chart's type, one of [`TYPES`].
fn chart_type(chart: &Map<String, Value>) -> Result<&str, String> {
    let kind = chart.get("type").ok_or("type is missing")?;
    let kind = kind.as_str().ok_or("type must be a string")?;
    if TYPES.contains(&kind) {
        Ok(kind)
    } else {
        Err(format!("type {kind:?} is not one of {}", TYPES.join(", ")))
    }
}

/// `value` as a non-empty string, called `name` in a problem.
fn text_of<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    let text = value.as_str().ok_or_else(|| format!("{name} must be a string"))?;
    if text.is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    Ok(text)
}

/// The chart's series entries, each still unchecked.
fn series_of(chart: &Map<String, Value>) -> Result<Vec<&Value>, String> {
    let series = chart.get("series").ok_or("series is missing")?;
    Ok(series.as_array().ok_or("series must be an array")?.iter().collect())
}

fn check_counts(kind: &str, series: usize, rows: usize) -> Result<(), String> {
    if !(1..=MAX_SERIES).contains(&series) {
        return Err(format!("series needs from 1 to {MAX_SERIES} entries, not {series}"));
    }
    if kind == "pie" && series != 1 {
        return Err(format!("a pie chart has exactly one series, not {series}"));
    }
    if !(1..=MAX_ROWS).contains(&rows) {
        return Err(format!("data needs from 1 to {MAX_ROWS} rows, not {rows}"));
    }
    if kind == "pie" && rows > MAX_SLICES {
        return Err(format!("a pie chart has at most {MAX_SLICES} slices, not {rows}"));
    }
    Ok(())
}

fn check_series(series: &[&Value]) -> Result<(), String> {
    for (index, entry) in series.iter().enumerate() {
        let number = index + 1;
        let entry = entry
            .as_object()
            .ok_or_else(|| format!("series {number} must be an object"))?;
        for key in ["field", "label"] {
            let value = entry
                .get(key)
                .ok_or_else(|| format!("series {number}: {key} is missing"))?;
            text_of(value, key).map_err(|problem| format!("series {number}: {problem}"))?;
        }
        if entry.get("unit").is_some_and(|unit| !unit.is_string()) {
            return Err(format!("series {number}: unit must be a string"));
        }
    }
    Ok(())
}

/// Checks each row: an object with the `x` field as a string or number, and every series field a number or null.
/// `series` is checked already, so each entry has a `field`. A pie takes no negative number.
fn check_rows(is_pie: bool, x: &str, series: &[&Value], rows: &[Value]) -> Result<(), String> {
    for (index, row) in rows.iter().enumerate() {
        let number = index + 1;
        let row = row
            .as_object()
            .ok_or_else(|| format!("row {number} is not an object"))?;
        match row.get(x) {
            None => return Err(format!("row {number} has no {x:?}")),
            Some(Value::String(_) | Value::Number(_)) => {}
            Some(other) => return Err(format!("row {number} has {other} for {x:?}, not a string or number")),
        }
        for field in series.iter().filter_map(|entry| entry["field"].as_str()) {
            match row.get(field) {
                None => return Err(format!("series {field:?}: row {number} has no value")),
                Some(Value::Null) => {}
                Some(Value::Number(value)) if is_pie && value.as_f64().is_some_and(|value| value < 0.0) => {
                    return Err(format!(
                        "series {field:?}: row {number} has {value}, a pie can't show a negative"
                    ));
                }
                Some(Value::Number(_)) => {}
                Some(other) => return Err(format!("series {field:?}: row {number} has {other}, not a number")),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;
    use crate::document::split_blocks;

    const BAR: &str = r#"{"type":"bar","title":"Runs","x":"week","stacked":false,
        "series":[{"field":"reached","label":"Reached","unit":"runs"},{"field":"failed","label":"Failed"}],
        "data":[{"week":"Oct 6","reached":12,"failed":2},{"week":"Oct 13","reached":18,"failed":null}]}"#;

    fn problem_of(content: &str) -> String {
        check_chart(content).expect_err("a problem")
    }

    #[gtest]
    fn valid_charts_pass() {
        let line =
            r#"{"type":"line","x":"n","series":[{"field":"v","label":"V"}],"data":[{"n":1,"v":1.5},{"n":2,"v":null}]}"#;
        let pie = r#"{"type":"pie","x":"name","series":[{"field":"v","label":"V"}],"data":[{"name":"a","v":3}]}"#;
        expect_that!(check_chart(BAR), ok(anything()));
        expect_that!(check_chart(line), ok(anything()));
        expect_that!(check_chart(pie), ok(anything()));
    }

    #[gtest]
    fn each_check_names_its_problem() {
        let one = r#""series":[{"field":"v","label":"V"}]"#;
        let row = r#""data":[{"x":"a","v":1}]"#;
        let cases: Vec<(String, &str)> = vec![
            ("{".to_owned(), "not valid JSON: "),
            ("[1]".to_owned(), "not a JSON object"),
            (
                format!(r#"{{"type":"bar","colour":1,"x":"x",{one},{row}}}"#),
                r#"unknown key "colour""#,
            ),
            (
                format!(
                    r#"{{"type":"bar","x":"x","series":[{{"field":"v","label":"V"}},{{"field":"w","label":"W","color":1}}],{row}}}"#
                ),
                r#"series 2: unknown key "color""#,
            ),
            (
                format!(r#"{{"type":"area","x":"x",{one},{row}}}"#),
                r#"type "area" is not one of bar, line, pie"#,
            ),
            (format!(r#"{{"x":"x",{one},{row}}}"#), "type is missing"),
            (format!(r#"{{"type":"bar",{one},{row}}}"#), "x is missing"),
            (format!(r#"{{"type":"bar","x":"x",{row}}}"#), "series is missing"),
            (format!(r#"{{"type":"bar","x":"x",{one}}}"#), "data is missing"),
            (
                format!(r#"{{"type":"bar","title":3,"x":"x",{one},{row}}}"#),
                "title must be a string",
            ),
            (
                format!(r#"{{"type":"line","stacked":true,"x":"x",{one},{row}}}"#),
                "stacked is only for bar charts",
            ),
            (
                format!(r#"{{"type":"bar","x":"x","series":[],{row}}}"#),
                "series needs from 1 to 8 entries, not 0",
            ),
            (
                format!(
                    r#"{{"type":"bar","x":"x","series":[{}],{row}}}"#,
                    [r#"{"field":"v","label":"V"}"#; 9].join(",")
                ),
                "series needs from 1 to 8 entries, not 9",
            ),
            (
                format!(
                    r#"{{"type":"pie","x":"x","series":[{},{}],{row}}}"#,
                    r#"{"field":"v","label":"V"}"#, r#"{"field":"w","label":"W"}"#
                ),
                "a pie chart has exactly one series, not 2",
            ),
            (
                format!(r#"{{"type":"bar","x":"x",{one},"data":[]}}"#),
                "data needs from 1 to 1000 rows, not 0",
            ),
            (
                format!(
                    r#"{{"type":"bar","x":"x",{one},"data":[{}]}}"#,
                    [r#"{"x":"a","v":1}"#; 1001].join(",")
                ),
                "data needs from 1 to 1000 rows, not 1001",
            ),
            (
                format!(r#"{{"type":"bar","x":"x",{one},"data":[{{"x":"a","v":1}},{{"v":2}}]}}"#),
                r#"row 2 has no "x""#,
            ),
            (
                format!(
                    r#"{{"type":"bar","x":"x",{one},"data":[{{"x":"a","v":1}},{{"x":"b","v":2}},{{"x":"c","v":"four"}}]}}"#
                ),
                r#"series "v": row 3 has "four", not a number"#,
            ),
            (
                format!(r#"{{"type":"bar","x":"x",{one},"data":[{{"x":"a"}}]}}"#),
                r#"series "v": row 1 has no value"#,
            ),
            (
                format!(r#"{{"type":"pie","x":"x",{one},"data":[{{"x":"a","v":-1}}]}}"#),
                r#"series "v": row 1 has -1, a pie can't show a negative"#,
            ),
            (
                format!(
                    r#"{{"type":"pie","x":"x",{one},"data":[{}]}}"#,
                    [r#"{"x":"a","v":1}"#; 9].join(",")
                ),
                "a pie chart has at most 8 slices, not 9",
            ),
        ];
        for (content, expected) in cases {
            expect_that!(problem_of(&content), starts_with(expected), "for {content}");
        }
    }

    #[gtest]
    fn null_values_are_allowed() {
        let content = r#"{"type":"bar","x":"x","series":[{"field":"v","label":"V"}],"data":[{"x":1,"v":null}]}"#;
        expect_that!(check_chart(content), ok(anything()));
    }

    #[gtest]
    fn every_bad_chart_is_reported_with_its_line() {
        let source = "# T\n\n```chart\n{\n```\n\n```Chart\n[]\n```\n\n```chart\n".to_owned() + BAR + "\n```\n";
        let blocks = split_blocks(&source).expect("valid source");

        expect_that!(
            check_charts(&source, &blocks),
            err(matches_pattern!(ValidationError::ChartInvalid {
                problems: elements_are![
                    starts_with("chart at line 3: not valid JSON"),
                    eq("chart at line 7: not a JSON object"),
                ],
            }))
        );
    }

    #[gtest]
    fn a_chart_in_a_quote_is_not_checked() {
        let source = "> ```chart\n> {\n> ```\n";
        let blocks = split_blocks(source).expect("valid source");

        expect_that!(check_charts(source, &blocks), ok(anything()));
    }
}
