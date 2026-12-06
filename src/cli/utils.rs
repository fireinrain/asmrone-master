use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;

#[derive(Debug, Args)]
pub struct UtilsArgs {
    #[command(subcommand)]
    pub command: UtilsCommand,
}

#[derive(Debug, Subcommand)]
pub enum UtilsCommand {
    /// Download and cache a work's cover image next to its files.
    Cover {
        /// Work id to fetch a cover for.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
    },
    /// Convert a WebVTT subtitle file into LRC.
    #[command(name = "vtt2lrc")]
    Vtt2Lrc {
        /// Path to the `.vtt` file.
        #[arg(value_name = "VTT")]
        input: std::path::PathBuf,
        /// Write the LRC here instead of next to the input file.
        #[arg(long, value_name = "LRC")]
        output: Option<std::path::PathBuf>,
    },
}

pub async fn run(ctx: &AppContext, args: UtilsArgs) -> Result<()> {
    match args.command {
        UtilsCommand::Cover { id } => cover(ctx, id).await,
        UtilsCommand::Vtt2Lrc { input, output } => vtt2lrc(&input, output),
    }
}

async fn cover(ctx: &AppContext, id: i64) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    let remote = crate::cli::dl::remote_id_for(ctx, local_id).await?;
    let bytes = ctx.api.cover(remote).await?;
    let dir = ctx.work_dir(local_id)?;
    let target = dir.join("cover.jpg");
    std::fs::write(&target, &bytes)
        .with_context(|| format!("cannot write {}", target.display()))?;
    println!("wrote {}", target.display());
    Ok(())
}

fn vtt2lrc(input: &std::path::Path, output: Option<std::path::PathBuf>) -> Result<()> {
    let raw = std::fs::read_to_string(input)
        .with_context(|| format!("cannot read {}", input.display()))?;
    let lrc = crate::domain::vtt::vtt_to_lrc(&raw, 2_000);
    let target = output.unwrap_or_else(|| input.with_extension("lrc"));
    std::fs::write(&target, lrc).with_context(|| format!("cannot write {}", target.display()))?;
    println!("wrote {}", target.display());
    Ok(())
}
