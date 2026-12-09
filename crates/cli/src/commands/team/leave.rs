//! `upheap team leave <team> [--block]`: leave a team, and with `--block` stop it adding you again.

use api_types::teams::LeaveTeamDto;
use clap::Args;

use crate::commands::SharedArgs;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct LeaveArgs {
    /// The team to leave: its slug
    #[arg(value_name = "TEAM")]
    pub team: String,
    /// Also stop the team's admins adding you again, until you run `upheap team unblock` or join through one of its
    /// invite links
    #[arg(long)]
    pub block: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Leaves the team. The server answers `204`, so `--quiet` and `--json` print nothing; its refusals (last admin,
/// personal team, not a member) are reported as they come.
pub async fn run(args: LeaveArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let team = &args.team;
    let body = LeaveTeamDto { block_adds: args.block };
    client
        .post_for_no_content(&["teams", team, "leave"], &body, &token)
        .await?;
    if out.mode() == Mode::Human {
        if args.block {
            out.line(&format!(
                "Left {team}. Its admins can't add you again until you run `upheap team unblock {team}` or join through one of its invite links."
            ))?;
        } else {
            out.line(&format!("Left {team}."))?;
        }
    }
    Ok(())
}
