//! `upheap notification list`: the notifications of the signed-in user, unseen first.

use api_types::notifications::{NotificationDto, NotificationKindDto, NotificationsDto, TeamMembershipDto};
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::output::{Cell, Mode, Output, Tone};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ListArgs {
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Lists the notifications as the server has them: unseen first, newest first in each group. `--quiet` prints the IDs
/// of the unseen ones, which `seen` takes, and `--json` the server's body.
pub async fn run(args: ListArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let fetched = client
        .get::<NotificationsDto>(&["me", "notifications"], NO_QUERY, &token)
        .await?;
    match out.mode() {
        Mode::Json => out.json(&fetched.body)?,
        Mode::Quiet => {
            for row in fetched.value.rows.iter().filter(|row| row.acknowledged_at.is_none()) {
                out.line(&row.id.to_string())?;
            }
        }
        Mode::Human if fetched.value.rows.is_empty() => out.line("You have no notifications.")?,
        Mode::Human => {
            let rows: Vec<Vec<Cell>> = fetched
                .value
                .rows
                .iter()
                .map(|row| {
                    let status = if row.acknowledged_at.is_none() {
                        Cell::new("new")
                    } else {
                        Cell::toned("seen", Tone::Dim)
                    };
                    vec![
                        Cell::toned(row.id.to_string(), Tone::Strong),
                        status,
                        Cell::new(text(row)),
                        Cell::toned(row.created_label.clone(), Tone::Dim),
                    ]
                })
                .collect();
            for line in out.render_table(&rows) {
                out.table_line("", &line)?;
            }
        }
    }
    Ok(())
}

/// What the notification tells, in a line.
fn text(row: &NotificationDto) -> String {
    match (row.kind, &row.team_added) {
        (NotificationKindDto::TeamAdded, Some(added)) => {
            let suffix = match added.membership {
                TeamMembershipDto::Member => "",
                TeamMembershipDto::Left => " · you left",
                TeamMembershipDto::Removed => " · you were removed",
            };
            format!(
                "{} added you to {} ({}){suffix}",
                added.actor.display_name, added.team.name, added.team.slug
            )
        }
        _ => "A notification this version of upheap can't show; upgrade it to read it".to_owned(),
    }
}
