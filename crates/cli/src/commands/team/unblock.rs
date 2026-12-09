//! `upheap team unblock <team>`: let a team you blocked add you again.

use api_types::me::TeamAddBlockListDto;
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct UnblockArgs {
    /// The team to unblock: its slug
    #[arg(value_name = "TEAM")]
    pub team: String,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Lifts the block on the team. The endpoint takes the team's ID, so the slug is found in the list of blocks first;
/// with no block on that team nothing is sent. `--quiet` and `--json` print nothing, since the server answers `204`.
pub async fn run(args: UnblockArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let team = &args.team;
    let blocks = client
        .get::<TeamAddBlockListDto>(&["me", "team-blocks"], NO_QUERY, &token)
        .await?
        .value
        .blocks;
    let Some(block) = blocks.iter().find(|block| block.team.slug == *team) else {
        if out.mode() == Mode::Human {
            out.line(&format!(
                "You haven't blocked {team}; `upheap team blocks` lists the teams you blocked."
            ))?;
        }
        return Ok(());
    };
    let id = block.team.id.to_string();
    client
        .delete_for_no_content(&["me", "team-blocks", &id], &token)
        .await?;
    if out.mode() == Mode::Human {
        out.line(&format!("Unblocked {}. Its admins can add you again.", block.team.slug))?;
    }
    Ok(())
}
