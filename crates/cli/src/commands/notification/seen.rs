//! `upheap notification seen <ID>` and `--all`: mark notifications seen.

use api_types::notifications::NotificationsDto;
use clap::Args;
use uuid::Uuid;

use crate::commands::SharedArgs;
use crate::commands::heap_api::is_not_found;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct SeenArgs {
    /// The notification to mark seen: its ID, as `upheap notification list` prints it
    #[arg(value_name = "ID", required_unless_present = "all", conflicts_with = "all")]
    pub id: Option<Uuid>,
    /// Mark all your notifications seen
    #[arg(long)]
    pub all: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Marks the notification, or all of them, seen. Marking one that is seen already is safe. `--json` prints the
/// server's body; `--quiet` prints nothing.
pub async fn run(args: SeenArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let body = serde_json::json!({});
    let (fetched, line) = match args.id {
        Some(id) => {
            let id = id.to_string();
            let fetched = client
                .post::<NotificationsDto>(&["me", "notifications", &id, "acknowledge"], &body, &token)
                .await
                .map_err(|err| {
                    if is_not_found(&err) {
                        CliError::NoSuchNotification { id }
                    } else {
                        err.into()
                    }
                })?;
            (fetched, "Marked it seen.")
        }
        None => {
            let fetched = client
                .post::<NotificationsDto>(&["me", "notifications", "acknowledge"], &body, &token)
                .await?;
            (fetched, "Marked all your notifications seen.")
        }
    };
    match out.mode() {
        Mode::Json => out.json(&fetched.body)?,
        Mode::Quiet => {}
        Mode::Human => out.line(line)?,
    }
    Ok(())
}
