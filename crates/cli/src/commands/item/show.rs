//! `upheap item show <item>`: one item in full, and with `--history` the changes made to it.

use api_types::audit::{AuditLogDto, AuditQueryDto};
use api_types::common::{
    BlockerGoneHowDto, ItemDto, MadeItemDto, MadeStepDto, QuestionDto, QuestionKindDto, QuestionStateDto, StepStateDto,
};
use api_types::turns::{AgentStateDto, GoalDto, ItemTurnDto, ReachDto, TurnDto, TurnEndDto, TurnSourceDto};
use api_types::work::{ItemRunDto, RunReviewDto};
use clap::Args;

use super::common::locate_item;
use crate::commands::comment::comment_lines;
use crate::commands::doc::{AuthorMarks, author_mark, document_rows, publisher};
use crate::commands::heap_api::{HeapApi, indented_context};
use crate::commands::work::end_word;
use crate::commands::work::run::format_duration;
use crate::commands::{HeapArgs, SharedArgs};
use crate::lookup::ItemName;
use crate::output::{Cell, Mode, Output, Tone, human_text};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ShowArgs {
    /// The item: its key, team/heap/key, or a link to it
    #[arg(value_name = "ITEM")]
    pub item: String,
    /// Add the changes made to the item, newest first
    #[arg(long)]
    pub history: bool,
    #[command(flatten)]
    pub heap: HeapArgs,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Prints the item. `--quiet` prints its key, and neither it nor `--json` without `--history` reads the history.
pub async fn run(args: ShowArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = ItemName::parse(&args.item)?;
    let at = locate_item(&args.item, name, args.heap.name.as_deref(), app)?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let heap = at.heap.resolve(&client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &heap,
    };
    let item = api.get_item(&args.item, &at.key).await?;
    let history = if args.history && out.mode() != Mode::Quiet {
        let query = AuditQueryDto {
            entity_id: Some(item.value.id),
            ..AuditQueryDto::default()
        };
        Some(api.get::<AuditLogDto>(&["audit"], &query).await?)
    } else {
        None
    };
    match (out.mode(), history) {
        (Mode::Quiet, _) => out.line(&item.value.key)?,
        (Mode::Json, None) => out.json(&item.body)?,
        // Both bodies were read as JSON already, so they make one JSON object as they came.
        (Mode::Json, Some(history)) => out.json(&format!(
            "{{\"item\":{},\"history\":{}}}",
            item.body.trim(),
            history.body.trim()
        ))?,
        (Mode::Human, history) => {
            let marks = AuthorMarks::for_run(app, item.value.holder.as_ref());
            render_item(&item.value, app.env.now, marks, out)?;
            if let Some(history) = history {
                render_history(&history.value, out)?;
            }
        }
    }
    Ok(())
}

/// What `item show` prints for `item` in human mode, without colour: the text an agent's brief carries. With marks,
/// its comments, replies and document rows say who wrote them.
pub(crate) fn item_text(item: &ItemDto, now: jiff::Timestamp, marks: AuthorMarks) -> String {
    human_text(|out| render_item(item, now, marks, out))
}

fn render_item(item: &ItemDto, now: jiff::Timestamp, marks: AuthorMarks, out: &mut Output) -> std::io::Result<()> {
    let head = [vec![
        Cell::toned(item.key.clone(), Tone::Strong),
        Cell::new(item.title.clone()),
    ]];
    for line in out.render_table(&head) {
        out.table_line("", &line)?;
    }
    let lines = out.render_table(&fields(item, now));
    for line in &lines {
        out.table_line("", line)?;
    }
    if let Some(turn) = &item.turn {
        out.line(&turn_text(turn))?;
        if let Some(reason) = turn
            .stuck_reason
            .as_deref()
            .filter(|reason| turn.stuck && !reason.is_empty())
        {
            out.line(&format!("  {}", reason.replace('\n', " ")))?;
        }
    }
    if let Some(text) = from_text(item) {
        out.line(&text)?;
    }
    let became = item.became.as_deref().unwrap_or_default();
    let became_steps = item.became_steps.as_deref().unwrap_or_default();
    let became_heaps = item.became_heaps.as_deref().unwrap_or_default();
    if !became.is_empty() || !became_steps.is_empty() || !became_heaps.is_empty() {
        out.line("Became:")?;
        for made in became {
            out.line(&format!("  {}", made_item_text(made)))?;
        }
        for made in became_steps {
            out.line(&format!("  {}", made_step_text(made)))?;
        }
        for made in became_heaps {
            out.line(&format!("  heap {}/{} \"{}\"", made.team_slug, made.slug, made.name))?;
        }
    }
    if let Some(description) = item.description.as_deref().filter(|text| !text.is_empty()) {
        out.line("")?;
        out.line_toned("Context", Tone::Strong)?;
        for line in indented_context(description) {
            out.line(&line)?;
        }
    }
    render_documents(item, marks, out)?;
    render_comments(item, marks, out)?;
    render_steps(item, marks, out)?;
    render_questions(item, marks, out)?;
    render_turns(item, out)?;
    render_runs(item, out)
}

/// The item's turns, newest first, when it has any: a heading with their count, and a line for each with when it
/// opened, where it went, who held it and how it ended.
fn render_turns(item: &ItemDto, out: &mut Output) -> std::io::Result<()> {
    // `null` (a list row) reads as no turns; `item show` reads a single item, which always has the array.
    let turns = item.turns.as_deref().unwrap_or_default();
    if turns.is_empty() {
        return Ok(());
    }
    out.line("")?;
    out.line_toned(&format!("Turns {}", turns.len()), Tone::Strong)?;
    let rows: Vec<Vec<Cell>> = turns
        .iter()
        .map(|turn| {
            let reach = if turn.reach == ReachDto::AllTheWay {
                ", all the way"
            } else {
                ""
            };
            let held_by = turn
                .held_by
                .as_ref()
                .map(|user| format!("held by {}", user.display_name))
                .unwrap_or_default();
            vec![
                Cell::new(turn.opened_label.clone()),
                Cell::new(format!("to {}{reach}", goal_text(turn.goal))),
                Cell::new(held_by),
                Cell::new(turn_end_text(turn)),
            ]
        })
        .collect();
    for line in out.render_table(&rows) {
        out.table_line("  ", &line)?;
    }
    Ok(())
}

/// How a turn ended and when, as `taken back by Ben, 14:02`; `open` while it is.
fn turn_end_text(turn: &ItemTurnDto) -> String {
    let word = match turn.end {
        None => return "open".to_owned(),
        Some(TurnEndDto::TakenBack) => "taken back",
        Some(TurnEndDto::Reached) => "reached",
        Some(TurnEndDto::HandedBack) => "handed back",
        Some(TurnEndDto::Unknown) => "ended",
    };
    let by = turn
        .ended_by
        .as_ref()
        .map(|user| format!(" by {}", user.display_name))
        .unwrap_or_default();
    let when = turn
        .ended_label
        .as_ref()
        .map(|label| format!(", {label}"))
        .unwrap_or_default();
    format!("{word}{by}{when}")
}

/// Whose agent has the item and where it stands, as `Ada's, queued since 14:02, no run`; none when no agent has
/// it. An unknown holder reads `an agent`, and an unknown person `its person`. An item with no turn of its own that
/// the note it was split from holds reads `Held with its note by Ada's agent, since 14:02`.
fn agent_text(item: &ItemDto) -> Option<String> {
    let holder = item.holder.as_ref().map(|holder| holder.display_name.as_str());
    let whose = holder.map_or_else(|| "an agent".to_owned(), |name| format!("{name}'s"));
    let turn = item.turn.as_ref();
    let state = match item.agent_state {
        AgentStateDto::None => {
            return item.held_with_note.as_ref().map(|held| {
                format!(
                    "Held with its note by {}'s agent, since {}",
                    held.holder.display_name, held.opened_label
                )
            });
        }
        AgentStateDto::Running => ", in a run".to_owned(),
        AgentStateDto::Queued => {
            // Queued since the send only while no run has had it; after a run it may have been back in the queue
            // for less.
            match turn.filter(|turn| turn.runs == 0) {
                Some(turn) => format!(", queued since {}, no run", turn.opened_label),
                None => ", queued".to_owned(),
            }
        }
        AgentStateDto::Blocked => ", waits until it's unblocked".to_owned(),
        AgentStateDto::Waits => format!(", waits for {}", holder.unwrap_or("its person")),
        AgentStateDto::Watching => match turn.and_then(|turn| turn.watch.as_ref()) {
            Some(watch) => format!(", watching pull request #{}", watch.number),
            None => ", watching a pull request".to_owned(),
        },
        AgentStateDto::Stuck => ", stuck".to_owned(),
        AgentStateDto::Unknown => String::new(),
    };
    Some(format!("{whose}{state}"))
}

/// The item's runs, newest first, when it has any: a heading with their count and cost, and a line for each with when
/// it started, how long the tool ran, from stage to goal, how it ended and what it cost, then the result or failure
/// and the links under it, and under those its review, when it has one, with its links.
fn render_runs(item: &ItemDto, out: &mut Output) -> std::io::Result<()> {
    // `null` (a list row) reads as no runs; `item show` reads a single item, which always has the array.
    let runs = item.runs.as_deref().unwrap_or_default();
    if runs.is_empty() {
        return Ok(());
    }
    out.line("")?;
    let heading = match item.runs_cost_usd {
        Some(cost) => format!("Runs {} · ${cost:.2}", runs.len()),
        None => format!("Runs {}", runs.len()),
    };
    out.line_toned(&heading, Tone::Strong)?;
    let rows: Vec<Vec<Cell>> = runs
        .iter()
        .map(|run| {
            vec![
                Cell::new(run.started_label.clone()),
                Cell::new(run_duration(run)),
                Cell::new(format!("{} → {}", run.from_stage.label(), run.goal.label())),
                Cell::new(end_word(run.end).unwrap_or(if run.end.is_none() { "running" } else { "unknown" })),
                Cell::new(run.cost_usd.map(|cost| format!("${cost:.2}")).unwrap_or_default()),
            ]
        })
        .collect();
    for (run, line) in runs.iter().zip(out.render_table(&rows)) {
        out.table_line("  ", &line)?;
        let text = run.result.as_deref().or(run.failure.as_deref());
        for text_line in text.iter().flat_map(|text| text.lines()) {
            out.line(&format!("    {}", text_line.replace('\t', "    ")))?;
        }
        for link in &run.links {
            out.line(&format!("    {link}"))?;
        }
        if let Some(review) = &run.review {
            out.line(&format!("    {}", review_text(review)))?;
            for link in &review.links {
                out.line(&format!("      {link}"))?;
            }
        }
    }
    Ok(())
}

/// A run's review as one line: `review`, then its model, why it failed or that it is still running, and its cost, as far
/// as they are known.
fn review_text(review: &RunReviewDto) -> String {
    let mut parts = vec!["review".to_owned()];
    parts.extend(review.model.clone());
    if let Some(failure) = &review.failure {
        parts.push(format!(
            "failed: {}",
            failure.split_whitespace().collect::<Vec<_>>().join(" ")
        ));
    } else if review.ended_at.is_none() {
        parts.push("running".to_owned());
    }
    parts.extend(review.cost_usd.map(|cost| format!("${cost:.2}")));
    parts.join("  ")
}

/// How long the run's tool ran, from the tool's own start and exit when both were recorded, else from the run's own.
/// Blank while the run hasn't ended.
fn run_duration(run: &ItemRunDto) -> String {
    let (start, end) = match (run.tool_started_at, run.tool_ended_at) {
        (Some(start), Some(end)) => (start, Some(end)),
        _ => (run.started_at, run.ended_at),
    };
    match end {
        Some(end) if run.end.is_some() => format_duration(end - start),
        _ => String::new(),
    }
}

/// An item a note became as one phrase: `n8c2d "Rotate staging" (Task, Open)`.
fn made_item_text(item: &MadeItemDto) -> String {
    format!(
        "{} \"{}\" ({}, {})",
        item.key,
        item.title,
        item.kind.label(),
        item.state.label()
    )
}

/// A step a note became as one phrase: `step k3x9a.4 "Run in staging" of k3x9a "Rotate the certs" (open)`.
fn made_step_text(step: &MadeStepDto) -> String {
    let state = match step.state {
        StepStateDto::Open => "open",
        StepStateDto::Ticked => "ticked",
        StepStateDto::Dropped => "dropped",
        StepStateDto::Unknown => "unknown",
    };
    format!(
        "step {}.{} \"{}\" of {} \"{}\" ({state})",
        step.task.key, step.number, step.title, step.task.key, step.task.title
    )
}

/// The item's documents, when it has any: a heading and a row for each, as `doc list` prints them.
fn render_documents(item: &ItemDto, marks: AuthorMarks, out: &mut Output) -> std::io::Result<()> {
    let documents = item.documents.as_deref().unwrap_or_default();
    if documents.is_empty() {
        return Ok(());
    }
    out.line("")?;
    out.line_toned("Documents", Tone::Strong)?;
    for line in out.render_table(&document_rows(&item.key, documents, marks)) {
        out.table_line("  ", &line)?;
    }
    Ok(())
}

/// The item's comments, when it has any: a heading and then the thread as `comment list` prints it.
fn render_comments(item: &ItemDto, marks: AuthorMarks, out: &mut Output) -> std::io::Result<()> {
    let lines = comment_lines(item, marks);
    if lines.is_empty() {
        return Ok(());
    }
    out.line("")?;
    out.line_toned("Comments", Tone::Strong)?;
    for line in lines {
        out.line(&line)?;
    }
    Ok(())
}

/// The task's steps, when it has any: a heading with the progress, and a line for each step in order, with its
/// context under it. Dropped steps say so; they are not in the progress.
fn render_steps(item: &ItemDto, marks: AuthorMarks, out: &mut Output) -> std::io::Result<()> {
    // `null` (a list row) reads as no steps; `item show` reads a single item, which always has the array.
    let steps = item.steps.as_deref().unwrap_or_default();
    if steps.is_empty() {
        return Ok(());
    }
    out.line("")?;
    match &item.step_progress {
        Some(progress) => out.line_toned(&format!("Steps {}/{}", progress.ticked, progress.total), Tone::Strong)?,
        None => out.line_toned("Steps", Tone::Strong)?,
    }
    let names: Vec<String> = steps
        .iter()
        .map(|step| format!("{}.{}", item.key, step.number))
        .collect();
    let width = names.iter().map(|name| name.chars().count()).max().unwrap_or(0);
    for (step, name) in steps.iter().zip(&names) {
        let mark = match step.state {
            StepStateDto::Open => "[ ]",
            StepStateDto::Ticked => "[x]",
            StepStateDto::Dropped => "[-]",
            StepStateDto::Unknown => "[?]",
        };
        let line = if matches!(marks, AuthorMarks::RelativeTo(_)) {
            // Marked by who last wrote its words: the last editor when there is one, else who added it.
            let author = match &step.edited_by {
                Some(editor) => publisher(Some(editor), step.edited_run_id, marks),
                None => publisher(step.created_by.as_ref(), step.run_id, marks),
            };
            format!("{mark} {name:<width$}  {author}: {}", step.title)
        } else {
            format!("{mark} {name:<width$}  {}", step.title)
        };
        match step.state {
            StepStateDto::Dropped => out.line_parts(&[(line.trim_end(), Tone::Plain), ("  dropped", Tone::Dim)])?,
            StepStateDto::Open | StepStateDto::Ticked | StepStateDto::Unknown => out.line(&line)?,
        }
        for context_line in step.context.iter().flat_map(|context| context.lines()) {
            out.line(&format!("        {}", context_line.replace('\t', "    ")))?;
        }
    }
    Ok(())
}

/// The item's questions and requests, when it has any, in number order: a line with the question's name, kind, state
/// and step, then its text, details, choices and reply, aligned under the name.
fn render_questions(item: &ItemDto, marks: AuthorMarks, out: &mut Output) -> std::io::Result<()> {
    // `null` (a list row) reads as no questions; `item show` reads a single item, which always has the array.
    let questions = item.questions.as_deref().unwrap_or_default();
    if questions.is_empty() {
        return Ok(());
    }
    out.line("")?;
    out.line_toned("Questions", Tone::Strong)?;
    let names: Vec<String> = questions
        .iter()
        .map(|question| format!("{}.q{}", item.key, question.number))
        .collect();
    let width = names.iter().map(|name| name.chars().count()).max().unwrap_or(0);
    let indent = " ".repeat(2 + width + 2);
    for (question, name) in questions.iter().zip(&names) {
        let mut head = format!("{} · {}", question_kind_text(question), question_state_text(question));
        if let Some(step) = question.step {
            head.push_str(&format!(" · step {}.{step}", item.key));
        }
        if question.changed_since_last_run {
            head.push_str(" · changed since your last run");
        }
        out.line(&format!("  {name:<width$}  {head}"))?;
        for line in question_lines(&item.key, question, marks) {
            out.line(&format!("{indent}{line}"))?;
        }
    }
    Ok(())
}

/// What goes under a question's head line, each line relative to the column the text starts at.
fn question_lines(key: &str, question: &QuestionDto, marks: AuthorMarks) -> Vec<String> {
    let mut lines = Vec::new();
    // A document review's link and piece are its document's page and name, which its document line says.
    if let Some(review) = question
        .review
        .as_ref()
        .filter(|_| question.kind != QuestionKindDto::DocumentReview)
    {
        lines.push(review.link.clone());
        if review.piece != review.link {
            lines.push(format!("Piece: {}", review.piece.replace('\t', "    ")));
        }
    }
    lines.extend(document_line(key, question));
    lines.push(question.text.replace('\t', "    "));
    for line in question.details.iter().flat_map(|details| details.lines()) {
        lines.push(format!("  {}", line.replace('\t', "    ")));
    }
    // A request, a review and a done proposal always have the two choices of their kind, which the reader knows.
    let fixed = matches!(
        question.kind,
        QuestionKindDto::Request
            | QuestionKindDto::Review
            | QuestionKindDto::DocumentReview
            | QuestionKindDto::DoneProposal
    );
    if !fixed && !question.choices.is_empty() {
        let how = if question.many { "pick any" } else { "pick one" };
        lines.push(format!("Choices ({how}): {}", question.choices.join(" · ")));
    }
    if let Some(reply) = &question.reply {
        let picked: Vec<&str> = reply
            .picked
            .iter()
            .filter_map(|index| question.choices.get(usize::try_from(*index).ok()?))
            .map(String::as_str)
            .collect();
        let mut arrow = String::from("→");
        if let Some(mark) = author_mark(reply.replied_by.as_ref(), None, marks) {
            arrow.push_str(&format!(" ({mark})"));
        }
        if !picked.is_empty() {
            arrow.push_str(&format!(" {}", picked.join(", ")));
        }
        let comment_lines: Vec<String> = reply
            .comment
            .iter()
            .flat_map(|comment| comment.lines())
            .map(|line| line.replace('\t', "    "))
            .collect();
        match comment_lines.as_slice() {
            [] => lines.push(arrow),
            [only] => lines.push(format!("{arrow} \"{only}\"")),
            many => {
                lines.push(arrow);
                lines.extend(many.iter().map(|line| format!("  {line}")));
            }
        }
    }
    lines
}

/// The document a question points at, as `document k3x9a.d1`; a document review adds the version and the round.
pub(crate) fn document_line(key: &str, question: &QuestionDto) -> Option<String> {
    let document = question.document.as_ref()?;
    let mut line = format!("document {key}.d{}", document.number);
    if let (Some(version), Some(review)) = (document.version, &question.review) {
        line.push_str(&format!(" · v{version}, round {}", review.round));
    }
    Some(line)
}

/// The kind as the head line reads it; a review also says its round.
pub(crate) fn question_kind_text(question: &QuestionDto) -> String {
    match (question.kind, &question.review) {
        (QuestionKindDto::Question, _) => "Question".to_owned(),
        (QuestionKindDto::Request, _) => "Request".to_owned(),
        (QuestionKindDto::Review, Some(review)) => format!("Review, round {}", review.round),
        (QuestionKindDto::Review, None) => "Review".to_owned(),
        (QuestionKindDto::DocumentReview, _) => "Document review".to_owned(),
        (QuestionKindDto::DoneProposal, _) => "Done proposal".to_owned(),
        (QuestionKindDto::Unknown, _) => "Other".to_owned(),
    }
}

/// The state as the head line reads it. An answered review says whether it was approved, and an answered done
/// proposal whether it was agreed to, by the pick: the first choice agrees.
fn question_state_text(question: &QuestionDto) -> &'static str {
    let agreed = question.reply.as_ref().map(|reply| reply.picked.first() == Some(&0));
    match (question.state, question.kind, agreed) {
        (QuestionStateDto::Answered, QuestionKindDto::Review | QuestionKindDto::DocumentReview, Some(true)) => {
            "approved"
        }
        (QuestionStateDto::Answered, QuestionKindDto::Review | QuestionKindDto::DocumentReview, Some(false)) => {
            "changes asked"
        }
        (QuestionStateDto::Answered, QuestionKindDto::DoneProposal, Some(true)) => "agreed",
        (QuestionStateDto::Answered, QuestionKindDto::DoneProposal, Some(false)) => "not yet",
        (QuestionStateDto::Open, ..) => "open",
        (QuestionStateDto::Answered, ..) => "answered",
        (QuestionStateDto::Withdrawn, ..) => "withdrawn",
        (QuestionStateDto::Unknown, ..) => "unknown",
    }
}

/// The item's labelled fields, as rows of label and value. Unset sizes, due time, tags and the rest are left out.
fn fields(item: &ItemDto, now: jiff::Timestamp) -> Vec<Vec<Cell>> {
    let mut rows = vec![vec![Cell::new("Kind"), Cell::new(item.kind.label())]];
    if let Some(stage) = item.stage {
        rows.push(vec![Cell::new("Stage"), Cell::new(stage.label())]);
    }
    if let Some(due) = item.due.as_ref().filter(|_| super::add::is_to_come(item, now)) {
        rows.push(vec![Cell::new("Joins list"), Cell::new(due.date.clone())]);
    }
    rows.push(vec![Cell::new("State"), Cell::new(item.state.label())]);
    if let Some(text) = agent_text(item) {
        rows.push(vec![Cell::new("Agent"), Cell::new(text)]);
    }
    rows.push(vec![Cell::new("Need"), Cell::new(item.need.label())]);
    if let Some(effort) = item.effort {
        rows.push(vec![Cell::new("Effort"), Cell::new(effort.label())]);
    }
    if let Some(impact) = item.impact {
        rows.push(vec![Cell::new("Impact"), Cell::new(impact.label())]);
    }
    if let Some(due) = &item.due {
        let label = if due.firm {
            format!("{} (firm)", due.label)
        } else {
            due.label.clone()
        };
        let tone = if due.overdue { Tone::Alert } else { Tone::Plain };
        rows.push(vec![Cell::new("Due"), Cell::toned(label, tone)]);
    }
    if !item.tags.is_empty() {
        rows.push(vec![Cell::new("Tags"), Cell::new(super::common::tags_text(item))]);
    }
    if let Some(blocker) = &item.blocked_by {
        // A blocker moved away is named with the heap it is in now, where its key is.
        let moved = item
            .blocker_gone
            .as_ref()
            .and_then(|gone| gone.moved_to.as_ref())
            .map(|heap| format!(", in {}", heap.name))
            .unwrap_or_default();
        rows.push(vec![
            Cell::new("Blocked by"),
            Cell::new(format!(
                "{}  {} ({}{moved})",
                blocker.key,
                blocker.title,
                blocker.state.label()
            )),
        ]);
    } else if item
        .blocker_gone
        .as_ref()
        .is_some_and(|gone| gone.how == BlockerGoneHowDto::Moved)
    {
        // A blocker in another team is never named.
        rows.push(vec![
            Cell::new("Blocked by"),
            Cell::new("an item moved to another team"),
        ]);
    }
    if let Some(reason) = &item.blocked_reason {
        rows.push(vec![Cell::new("Blocked because"), Cell::new(reason.clone())]);
    }
    for parameter in &item.parameters {
        let Some(option) = &parameter.option else {
            continue;
        };
        let archived = if option.archived || parameter.parameter_archived {
            " (archived)"
        } else {
            ""
        };
        rows.push(vec![
            Cell::new(parameter.name.clone()),
            Cell::new(format!("{}{archived}", option.label)),
        ]);
    }
    rows.push(vec![
        Cell::new("Created"),
        Cell::new(with_author(&item.created_label, item.created_by.as_ref())),
    ]);
    if let Some(label) = &item.closed_label {
        rows.push(vec![
            Cell::new("Closed"),
            Cell::new(with_author(label, item.closed_by.as_ref())),
        ]);
    }
    if let Some(changed_at) = item.changed_at {
        rows.push(vec![Cell::new("Changed at"), Cell::new(changed_at.to_string())]);
    }
    rows
}

/// Where the item came from, when it has an origin or an agent run added it. `From: k3x9a "Rotate the certs" (Task,
/// acme/ops), added by an agent run`; `From: an agent run` when the origin isn't one the caller can see.
fn from_text(item: &ItemDto) -> Option<String> {
    match (&item.origin, item.added_in_run) {
        (Some(origin), added_in_run) => {
            let heap = &origin.heap;
            let mut text = format!(
                "From: {} \"{}\" ({}, {}/{})",
                origin.key,
                origin.title.replace('\n', " "),
                origin.kind.label(),
                heap.team_slug,
                heap.slug
            );
            if added_in_run {
                text.push_str(", added by an agent run");
            }
            Some(text)
        }
        (None, true) => Some("From: an agent run".to_owned()),
        (None, false) => None,
    }
}

/// ` Waits until it's unblocked.` for an item with an agent that can't start while it is blocked.
pub(super) fn held_text(item: &ItemDto) -> &'static str {
    if item.agent_state == AgentStateDto::Blocked {
        " Waits until it's unblocked."
    } else {
        ""
    }
}

/// The open turn as one line: where it goes, the reach when it is all the way, the person's line in quotes, and
/// whether the heap prepared it. `Turn: to defined, all the way. "Use the new CA." Prepared on add.`
pub(super) fn turn_text(turn: &TurnDto) -> String {
    let mut text = format!("Turn: to {}", goal_text(turn.goal));
    if turn.reach == ReachDto::AllTheWay {
        text.push_str(", all the way");
    }
    text.push('.');
    if let Some(line) = turn.line.as_deref().filter(|line| !line.is_empty()) {
        text.push_str(&format!(" \"{}\".", line.replace('\n', " ")));
    }
    if turn.source == TurnSourceDto::Prepare {
        text.push_str(" Prepared on add.");
    }
    if turn.runs > 0 {
        text.push_str(&format!(" Runs: {}.", turn.runs));
    }
    if turn.stuck {
        text.push_str(&format!(" Stuck: {} runs in a row failed.", turn.failed_runs));
    }
    text
}

const fn goal_text(goal: GoalDto) -> &'static str {
    match goal {
        GoalDto::WithContext => "with context",
        GoalDto::Defined => "defined",
        GoalDto::Done => "done",
        GoalDto::Unknown => "unknown",
    }
}

/// `label`, followed by `by <name>` when the server says who.
fn with_author(label: &str, by: Option<&api_types::common::UserRefDto>) -> String {
    match by {
        Some(user) => format!("{label} by {}", user.display_name),
        None => label.to_owned(),
    }
}

/// The history as the server wrote it: a line for each entry, newest first, and under it a line for each change.
fn render_history(log: &AuditLogDto, out: &mut Output) -> std::io::Result<()> {
    out.line("")?;
    out.line_toned("History", Tone::Strong)?;
    let rows: Vec<Vec<Cell>> = log
        .entries
        .iter()
        .map(|entry| {
            vec![
                Cell::toned(entry.created_label.clone(), Tone::Dim),
                // An agent's change reads as the agent's, not as the person's whose sign-in it used.
                Cell::new(match entry.run {
                    Some(_) => format!("{}'s agent {}", entry.actor.display_name, entry.phrase),
                    None => format!("{} {}", entry.actor.display_name, entry.phrase),
                }),
            ]
        })
        .collect();
    let lines = out.render_table(&rows);
    for (entry, line) in log.entries.iter().zip(&lines) {
        out.table_line("", line)?;
        for change in &entry.changes {
            out.line(&format!(
                "  {}: {} → {}",
                change.label,
                change.before.as_deref().unwrap_or("none"),
                change.after.as_deref().unwrap_or("none")
            ))?;
        }
    }
    if log.next_cursor.is_some() {
        out.line("")?;
        out.line_toned(
            &format!(
                "The {} most recent changes; older ones are in the web app.",
                log.entries.len()
            ),
            Tone::Dim,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;
    use serde_json::json;
    use uuid::Uuid;

    use super::super::common::tests::held_item;
    use super::*;

    #[gtest]
    fn the_agent_row_says_the_item_is_held_with_its_note() -> googletest::Result<()> {
        verify_that!(
            agent_text(&held_item("none", None, Some("Ada"))?),
            some(eq("Held with its note by Ada's agent, since 14:02"))
        )?;
        verify_that!(
            agent_text(&held_item("running", Some("Ben"), None)?),
            some(eq("Ben's, in a run"))
        )?;
        verify_that!(agent_text(&held_item("none", None, None)?), none())
    }

    fn answered(replied_by: Uuid) -> googletest::Result<QuestionDto> {
        Ok(serde_json::from_value(json!({
            "number": 1, "kind": "question", "text": "Which one?", "details": null, "choices": ["A", "B"],
            "many": false, "step": null, "review": null, "document": null, "state": "answered",
            "asked_by": null, "asked_at": 0, "asked_label": "today",
            "reply": {
                "picked": [0], "comment": "ok", "replied_by": { "id": replied_by, "display_name": "Ada" },
                "replied_at": 0, "replied_label": "today",
            },
            "version": 1, "allowed_actions": [],
        }))?)
    }

    #[gtest]
    fn a_reply_is_marked_by_account_with_marks_on_and_unchanged_with_them_off() -> googletest::Result<()> {
        let holder = Uuid::from_u128(1);
        let question = answered(Uuid::from_u128(2))?;
        let by_holder = answered(holder)?;
        let marks = AuthorMarks::RelativeTo(Some(holder));

        let lines = |question, marks| question_lines("k3x9a", question, marks);

        verify_that!(lines(&question, marks).last(), some(eq("→ (a teammate) A \"ok\"")))?;
        verify_that!(lines(&by_holder, marks).last(), some(eq("→ (the person) A \"ok\"")))?;
        verify_that!(lines(&question, AuthorMarks::Off).last(), some(eq("→ A \"ok\"")))
    }

    fn with_steps() -> googletest::Result<ItemDto> {
        let holder = Uuid::from_u128(1);
        let step = |number: u32, title: &str, created_by: Option<Uuid>, run_id: Option<Uuid>| {
            json!({
                "id": Uuid::from_u128(u128::from(number) + 100), "number": number, "title": title, "context": null,
                "state": "open", "version": 1, "origin": null, "allowed_actions": [], "run_id": run_id,
                "created_by": created_by.map(|id| json!({ "id": id, "display_name": "Ada" })),
            })
        };
        let item = json!({
            "id": Uuid::from_u128(50), "key": "k3x9a", "heap_id": Uuid::from_u128(51), "title": "Rotate the certs",
            "description": null, "kind": "task", "stage": "as_written", "stage_choices": [], "state": "open",
            "blocked_by": null, "need": "expected", "effort": null, "impact": null, "due": null, "tags": [],
            "parameters": [], "created_at": 0, "created_label": "today", "created_by": null, "closed_at": null,
            "closed_label": null, "closed_by": null, "closed_group": null, "step_progress": null, "version": 1,
            "allowed_actions": [], "arrives_at": null,
            "steps": [
                step(1, "Inventory", None, None),
                step(2, "Run in staging", Some(holder), Some(Uuid::from_u128(9))),
            ],
        });
        Ok(serde_json::from_value(item)?)
    }

    #[gtest]
    fn a_step_is_marked_by_account_with_marks_on_and_unchanged_with_them_off() -> googletest::Result<()> {
        let item = with_steps()?;
        let now = jiff::Timestamp::UNIX_EPOCH;
        let marked = item_text(&item, now, AuthorMarks::RelativeTo(Some(Uuid::from_u128(1))));
        let plain = item_text(&item, now, AuthorMarks::Off);

        verify_that!(
            marked,
            contains_substring("[ ] k3x9a.1  (a teammate) Someone: Inventory")
        )?;
        verify_that!(
            marked,
            contains_substring("[ ] k3x9a.2  (the person's agent) Ada's agent: Run in staging")
        )?;
        verify_that!(plain, contains_substring("[ ] k3x9a.1  Inventory"))?;
        verify_that!(plain, contains_substring("[ ] k3x9a.2  Run in staging"))
    }
}
