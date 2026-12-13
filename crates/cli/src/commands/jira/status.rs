//! `upheap jira status`: the Jira site the server is set up with and how its account was last checked.

use api_types::jira::{JiraCheckDto, JiraCheckStatusDto, JiraDto};
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::commands::heap_api::is_not_found;
use crate::output::{Cell, Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct StatusArgs {
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Prints the site, the Jira account and the last check. `--json` prints the server's body and `--quiet` the check's
/// status word, or `unchecked` before the first one.
pub async fn run(args: StatusArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let fetched = client
        .get::<JiraDto>(&["jira"], NO_QUERY, &token)
        .await
        .map_err(|err| {
            if is_not_found(&err) {
                CliError::NoJiraSync
            } else {
                err.into()
            }
        })?;
    match out.mode() {
        Mode::Json => out.json(&fetched.body)?,
        Mode::Quiet => out.line(status_word(fetched.value.check.as_ref()))?,
        Mode::Human => {
            let jira = &fetched.value;
            let account = jira
                .check
                .as_ref()
                .and_then(|check| check.account.as_ref())
                .map_or_else(
                    || "-".to_owned(),
                    |account| format!("{} ({})", account.display_name, account.account_id),
                );
            let rows = vec![
                vec![Cell::new("Site"), Cell::new(jira.site.clone())],
                vec![Cell::new("Account"), Cell::new(account)],
                vec![Cell::new("Last check"), Cell::new(last_check(jira.check.as_ref()))],
            ];
            for line in out.render_table(&rows) {
                out.table_line("", &line)?;
            }
        }
    }
    Ok(())
}

fn status_word(check: Option<&JiraCheckDto>) -> &'static str {
    match check.map(|check| check.status) {
        None => "unchecked",
        Some(JiraCheckStatusDto::Ok) => "ok",
        Some(JiraCheckStatusDto::Refused) => "refused",
        Some(JiraCheckStatusDto::Failed) => "failed",
        Some(JiraCheckStatusDto::Unknown) => "unknown",
    }
}

/// When the account was last checked and how it went. The API has no label for the time, so it is the UTC timestamp.
fn last_check(check: Option<&JiraCheckDto>) -> String {
    let Some(check) = check else {
        return "not yet: the server's first tick checks the account".to_owned();
    };
    let at = jiff::Timestamp::from_millisecond(check.at).map_or_else(
        |_| check.at.to_string(),
        |at| at.strftime("%Y-%m-%d %H:%M UTC").to_string(),
    );
    match (&check.message, status_word(Some(check))) {
        (Some(message), word) => format!("{at}: {word}: {message}"),
        (None, word) => format!("{at}: {word}"),
    }
}
