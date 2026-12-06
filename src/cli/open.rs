use std::path::Path;

use anyhow::{Context, Result};
use clap::Args;

use crate::cli::context::AppContext;
use crate::storage::files::Location;

/// `asmrone-master open` — open a stored work's directory in the file manager.
#[derive(Debug, Args)]
pub struct OpenArgs {
    /// Work id to open; accepts RJ/VJ/BJ codes and remote ids.
    #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
    pub id: i64,
    /// Prefer the download copy when a work exists in both directories.
    #[arg(long)]
    pub download: bool,
}

pub async fn run(ctx: &AppContext, args: OpenArgs) -> Result<()> {
    let local_id = ctx.resolve_local(args.id).await?;
    let prefer = if args.download {
        Location::Download
    } else {
        Location::Storage
    };
    let Some(location) = ctx.files.locate(local_id, prefer)? else {
        anyhow::bail!(
            "{} is not present in download or storage",
            crate::cli::label(local_id)
        );
    };
    let path = ctx.files.work_path(local_id, location)?;
    open_path(&path)?;
    println!("opened {}", path.display());
    Ok(())
}

/// Open a directory using the platform's default file manager.
///
/// Shared with `library which --show` so both commands behave identically.
pub fn open_path(path: &Path) -> Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .with_context(|| format!("cannot open {} with {opener}", path.display()))?;
    Ok(())
}
