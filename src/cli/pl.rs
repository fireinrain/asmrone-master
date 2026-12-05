use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;

#[derive(Debug, Args)]
pub struct PlArgs {
    #[command(subcommand)]
    pub command: PlCommand,
}

#[derive(Debug, Subcommand)]
pub enum PlCommand {
    /// List local and cloud playlists.
    List {
        /// Only list cloud playlists.
        #[arg(long)]
        cloud: bool,
        /// Only list local playlists.
        #[arg(long, conflicts_with = "cloud")]
        local: bool,
    },
    /// Create a playlist locally and optionally on the cloud.
    Create {
        /// Playlist name.
        #[arg(value_name = "NAME")]
        name: String,
        /// Playlist description.
        #[arg(long, default_value = "")]
        description: String,
        /// Privacy: 0 public, 1 private, 2 unlisted.
        #[arg(long, default_value_t = 0)]
        privacy: i64,
        /// Also create the playlist on the cloud.
        #[arg(long)]
        push: bool,
        /// Work ids to add right away.
        #[arg(long, value_name = "ID", value_delimiter = ',')]
        works: Vec<i64>,
    },
    /// Add works to a playlist.
    Add {
        /// Playlist id or name.
        #[arg(value_name = "PLAYLIST")]
        playlist: String,
        /// Work ids to add.
        #[arg(value_name = "ID", value_delimiter = ',', required = true)]
        works: Vec<i64>,
        /// Also add them to the matching cloud playlist.
        #[arg(long)]
        push: bool,
    },
    /// Remove playlists by numeric id.
    Remove {
        /// Local playlist ids to remove.
        #[arg(value_name = "ID", value_delimiter = ',', required = true)]
        ids: Vec<i64>,
    },
}

pub async fn run(ctx: &AppContext, args: PlArgs) -> Result<()> {
    match args.command {
        PlCommand::List { cloud, local } => list(ctx, cloud, local).await,
        PlCommand::Create {
            name,
            description,
            privacy,
            push,
            works,
        } => create(ctx, name, description, privacy, push, works).await,
        PlCommand::Add {
            playlist,
            works,
            push,
        } => add(ctx, playlist, works, push).await,
        PlCommand::Remove { ids } => remove(ctx, ids).await,
    }
}

async fn list(ctx: &AppContext, cloud_only: bool, local_only: bool) -> Result<()> {
    if !cloud_only {
        let db = ctx.db.lock().await;
        let local = db.list_playlists(None)?;
        if local.is_empty() {
            println!("(no local playlists)");
        }
        for playlist in local {
            println!(
                "[local {}] {}  ({} works)",
                playlist.id, playlist.name, playlist.works_count
            );
        }
    }
    if !local_only {
        let (cloud, total) = ctx.api.playlists(1, 100, "all").await?;
        if cloud.is_empty() {
            println!("(no cloud playlists)");
        }
        for playlist in cloud {
            println!(
                "[cloud {}] {}  ({} works, {total} total)",
                playlist.id, playlist.name, playlist.works_count
            );
        }
    }
    Ok(())
}

async fn create(
    ctx: &AppContext,
    name: String,
    description: String,
    privacy: i64,
    push: bool,
    works: Vec<i64>,
) -> Result<()> {
    let playlist = {
        let mut db = ctx.db.lock().await;
        db.create_playlist(&name, &description, privacy)?
    };
    println!("created local playlist {} ({})", playlist.id, playlist.name);
    if !works.is_empty() {
        add_local(ctx, playlist.id, works.clone()).await?;
    }
    if push {
        let message = ctx
            .api
            .create_playlist(&name, &description, privacy, &works)
            .await?;
        println!("cloud response: {message}");
    }
    Ok(())
}

async fn add(ctx: &AppContext, identifier: String, works: Vec<i64>, push: bool) -> Result<()> {
    let playlist = {
        let db = ctx.db.lock().await;
        db.get_playlist(&identifier)?
    };
    add_local(ctx, playlist.id, works.clone()).await?;
    if push {
        let remote = playlist
            .remote_id
            .as_deref()
            .context("playlist has no cloud id; create it with `--push` first")?;
        ctx.api.add_playlist_works(remote, &works).await?;
        println!("cloud playlist {remote}: added {} work(s)", works.len());
    }
    Ok(())
}

async fn add_local(ctx: &AppContext, playlist_id: i64, works: Vec<i64>) -> Result<()> {
    let mut local_ids = Vec::with_capacity(works.len());
    for id in works {
        local_ids.push(ctx.resolve_local(id).await?);
    }
    let added = {
        let mut db = ctx.db.lock().await;
        db.add_playlist_works(playlist_id, &local_ids)?
    };
    println!("local playlist {playlist_id}: added {added} work(s)");
    Ok(())
}

async fn remove(ctx: &AppContext, ids: Vec<i64>) -> Result<()> {
    let removed = {
        let mut db = ctx.db.lock().await;
        db.remove_playlists(&ids)?
    };
    println!("removed {removed} local playlist(s)");
    Ok(())
}
