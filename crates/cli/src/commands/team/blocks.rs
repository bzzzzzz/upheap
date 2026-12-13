//! `upheap team blocks`: the teams you blocked from adding you.

use api_types::me::TeamAddBlockListDto;
use clap::Args;

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::output::{Cell, Mode, Output, Tone};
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
            let rows: Vec<Vec<Cell>> = fetched
                .value
                .blocks
                .iter()
                .map(|block| {
                    vec![
                        Cell::toned(block.team.slug.clone(), Tone::Strong),
                        Cell::new(block.team.name.clone()),
                        Cell::toned(format!("blocked {}", block.created_label), Tone::Dim),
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
