//! The person's comments that came in while a run works: shown on stderr before each command the run makes.
//!
//! The server keeps, per run, the highest comment number it has been shown, so each comment comes once. The end
//! commands don't fetch first: the server refuses them while a comment is unshown, and the refusal shows it
//! (architecture.md, Data model, Runs).

use api_types::work::NewCommentsDto;

use crate::client::ClientError;
use crate::commands::SharedArgs;
use crate::output::Output;
use crate::{App, CliError};

/// Prints, on stderr, each comment the person added to the run's item since the run was last shown any, before the
/// command's own output, in every output mode. Does nothing without `UPHEAP_RUN`. A `404` (a server without the
/// route, or a run it doesn't know) counts as no comments. Any other failure is a warning, and the command runs: the
/// server still refuses the end commands while a comment is unshown, so none is missed.
pub(crate) async fn show_new_comments(app: &App, shared: &SharedArgs, out: &mut Output) -> Result<(), CliError> {
    let Some(run) = app.env.run.as_deref() else {
        return Ok(());
    };
    let client = app.client(app.server(shared)?)?;
    let token = app.access_token(&client).await?;
    let fetched = client
        .post::<NewCommentsDto>(&["work", "runs", run, "new-comments"], &serde_json::json!({}), &token)
        .await;
    let news = match fetched {
        Ok(fetched) => fetched.value,
        Err(ClientError::Problem { problem, .. }) if problem.status == 404 => return Ok(()),
        Err(err) => {
            out.note(&format!("warning: couldn't check for new comments on the item: {err}"))?;
            return Ok(());
        }
    };
    for comment in &news.comments {
        let author = comment
            .created_by
            .as_ref()
            .map_or("Someone", |user| user.display_name.as_str());
        out.note(&format!(
            "New comment from {author} while you work ({}.c{}, {}):",
            news.key, comment.number, comment.created_label
        ))?;
        // One line at a time: a line break in a note would be made harmless.
        for line in comment.body.lines() {
            out.note(line)?;
        }
        out.note("")?;
    }
    Ok(())
}
