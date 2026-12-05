use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;
use crate::storage::files::Location;

#[derive(Debug, Args)]
pub struct FileArgs {
    #[command(subcommand)]
    pub command: FileCommand,
}

#[derive(Debug, Subcommand)]
pub enum FileCommand {
    /// Move a work from the download directory into storage.
    Store {
        /// Work ids to store; accepts RJ ids and remote ids.
        #[arg(value_name = "ID", required = true)]
        ids: Vec<i64>,
        /// Replace existing files in storage.
        #[arg(long)]
        replace: bool,
    },
    /// List work ids present in a directory.
    List {
        /// Which directory to scan: download or storage.
        #[arg(value_name = "LOCATION", default_value = "storage")]
        location: String,
    },
    /// Print the resolved path of a work.
    Which {
        /// Work id to locate.
        #[arg(value_name = "ID")]
        id: i64,
    },
    /// Rebuild symlinks in the configured view directory.
    RefreshView,
    /// Remove one work's symlink from the view directory.
    RemoveView {
        /// Work id whose link should be removed.
        #[arg(value_name = "ID")]
        id: i64,
    },
}

pub async fn run(ctx: &AppContext, args: FileArgs) -> Result<()> {
    match args.command {
        FileCommand::Store { ids, replace } => store(ctx, ids, replace).await,
        FileCommand::List { location } => list(ctx, &location),
        FileCommand::Which { id } => which(ctx, id).await,
        FileCommand::RefreshView => refresh_view(ctx),
        FileCommand::RemoveView { id } => remove_view(ctx, id).await,
    }
}

async fn store(ctx: &AppContext, ids: Vec<i64>, replace: bool) -> Result<()> {
    for id in ids {
        let local_id = ctx.resolve_local(id).await?;
        match ctx.files.store(local_id, replace) {
            Ok(count) => {
                println!("RJ{local_id}: stored {count} files");
                let mut db = ctx.db.lock().await;
                db.set_stored(local_id, true)?;
                drop(db);
                if ctx.files.remove_view_link(local_id).unwrap_or(false) {
                    let _ = ctx.files.refresh_view();
                }
            }
            Err(err) => eprintln!("RJ{local_id}: {err}"),
        }
    }
    Ok(())
}

fn list(ctx: &AppContext, location: &str) -> Result<()> {
    let location = parse_location(location)?;
    let ids = ctx.files.list(location)?;
    if ids.is_empty() {
        println!("no works found in {}", location.as_str());
        return Ok(());
    }
    for id in ids {
        println!("RJ{id}");
    }
    Ok(())
}

async fn which(ctx: &AppContext, id: i64) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    let exists = ctx.files.exists(local_id)?;
    if !exists.any() {
        anyhow::bail!("RJ{local_id} is not present in download or storage");
    }
    let location = ctx
        .files
        .locate(local_id, Location::Storage)?
        .with_context(|| format!("RJ{local_id} is not present"))?;
    println!(
        "{} ({})",
        ctx.files.work_path(local_id, location)?.display(),
        exists.describe()
    );
    Ok(())
}

fn refresh_view(ctx: &AppContext) -> Result<()> {
    match ctx.files.refresh_view()? {
        Some(count) => println!("linked {count} works into the view directory"),
        None => println!("no view directory configured"),
    }
    Ok(())
}

async fn remove_view(ctx: &AppContext, id: i64) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    if ctx.files.remove_view_link(local_id)? {
        println!("RJ{local_id}: view link removed");
    } else {
        println!("RJ{local_id}: no view link to remove");
    }
    Ok(())
}

fn parse_location(raw: &str) -> Result<Location> {
    match raw.to_ascii_lowercase().as_str() {
        "download" | "dl" => Ok(Location::Download),
        "storage" => Ok(Location::Storage),
        other => anyhow::bail!("unknown location `{other}`; use download or storage"),
    }
}
