//! `upheap team blocks`: the teams you blocked from adding you.

use api_types::me::TeamAddBlockListDto;
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::output::{Mode, Output, Tone};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct BlocksArgs {
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Lists the blocks, newest first as the server has them: each team's slug, name and when. `--quiet` prints the slugs
/// one per line and `--json` the server's body.
pub async fn run(args: BlocksArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let fetched = client
        .get::<TeamAddBlockListDto>(&["me", "team-blocks"], NO_QUERY, &token)
        .await?;
    match out.mode() {
        Mode::Json => out.json(&fetched.body)?,
        Mode::Quiet => {
            for block in &fetched.value.blocks {
                out.line(&block.team.slug)?;
            }
        }
        Mode::Human if fetched.value.blocks.is_empty() => {
            out.line("You haven't blocked any team. `upheap team leave <team> --block` makes one.")?;
        }
        Mode::Human => {
            for block in &fetched.value.blocks {
                let blocked = format!("blocked {}", block.created_label);
                out.line_parts(&[
                    (block.team.slug.as_str(), Tone::Strong),
                    ("  ", Tone::Plain),
                    (block.team.name.as_str(), Tone::Plain),
                    ("  ", Tone::Plain),
                    (blocked.as_str(), Tone::Dim),
                ])?;
            }
        }
    }
    Ok(())
}
