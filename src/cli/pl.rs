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
        /// Privacy: 0 private, 1 unlisted, 2 public.
        #[arg(long, default_value_t = 0, value_parser = privacy_parser())]
        privacy: i64,
        /// Also create the playlist on the cloud.
        #[arg(long)]
        push: bool,
        /// Work ids to add right away.
        #[arg(long, value_name = "ID", value_delimiter = ',', value_parser = crate::cli::work_id)]
        works: Vec<i64>,
    },
    /// Add works to a playlist.
    Add {
        /// Playlist id or name.
        #[arg(value_name = "PLAYLIST")]
        playlist: String,
        /// Work ids to add.
        #[arg(value_name = "ID", value_delimiter = ',', required = true, value_parser = crate::cli::work_id)]
        works: Vec<i64>,
        /// Also add them to the matching cloud playlist.
        #[arg(long)]
        push: bool,
    },
    /// Remove playlists by numeric id, locally and optionally on the cloud.
    Remove {
        /// Playlist ids to remove.
        #[arg(value_name = "ID", value_delimiter = ',', required = true)]
        ids: Vec<i64>,
        /// Also delete the matching cloud playlist.
        #[arg(long)]
        cloud: bool,
    },
    /// Show the works inside a playlist.
    Works {
        /// Playlist id or name.
        #[arg(value_name = "PLAYLIST")]
        playlist: String,
        /// Read the playlist from the cloud instead of the local database.
        #[arg(long)]
        cloud: bool,
        /// Cloud page to fetch (ignored for local playlists).
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// Cloud page size (ignored for local playlists).
        #[arg(long, default_value_t = 20)]
        page_size: u32,
    },
    /// Remove works from a playlist.
    Drop {
        /// Playlist id or name.
        #[arg(value_name = "PLAYLIST")]
        playlist: String,
        /// Work ids to remove.
        #[arg(value_name = "ID", value_delimiter = ',', required = true, value_parser = crate::cli::work_id)]
        works: Vec<i64>,
        /// Also remove them from the matching cloud playlist.
        #[arg(long)]
        push: bool,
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
        PlCommand::Remove { ids, cloud } => remove(ctx, ids, cloud).await,
        PlCommand::Works {
            playlist,
            cloud,
            page,
            page_size,
        } => works(ctx, playlist, cloud, page, page_size).await,
        PlCommand::Drop {
            playlist,
            works,
            push,
        } => drop_works(ctx, playlist, works, push).await,
    }
}

/// Translate a friendly playlist alias into its cloud id.
///
/// `[playlist_aliases]` maps names like `liked` to the server's system
/// playlist ids, so users can type the short name anywhere a playlist is
/// accepted instead of memorising opaque ids.
fn alias(ctx: &AppContext, identifier: &str) -> String {
    ctx.config
        .playlist_aliases
        .get(identifier)
        .cloned()
        .unwrap_or_else(|| identifier.to_string())
}

async fn list(ctx: &AppContext, cloud_only: bool, local_only: bool) -> Result<()> {
    if !cloud_only {
        let local = {
            let db = ctx.db.lock().await;
            db.list_playlists(None)?
        };
        if local.is_empty() {
            println!("(no local playlists)");
        } else if ctx.pretty {
            let records: Vec<Vec<String>> = local
                .iter()
                .map(|playlist| {
                    vec![
                        playlist.id.to_string(),
                        playlist.name.clone(),
                        playlist.works_count.to_string(),
                    ]
                })
                .collect();
            crate::cli::table::print(
                &["id", "name", "works"],
                &records,
                &[
                    crate::cli::table::Align::Right,
                    crate::cli::table::Align::Left,
                    crate::cli::table::Align::Right,
                ],
            );
        } else {
            for playlist in local {
                println!(
                    "[local {}] {}  ({} works)",
                    playlist.id, playlist.name, playlist.works_count
                );
            }
        }
    }
    if !local_only {
        let (cloud, total) = ctx.api.playlists(1, 100, "all").await?;
        if cloud.is_empty() {
            println!("(no cloud playlists)");
        } else if ctx.pretty {
            let records: Vec<Vec<String>> = cloud
                .iter()
                .map(|playlist| {
                    vec![
                        playlist.id.to_string(),
                        playlist.name.clone(),
                        playlist.works_count.to_string(),
                    ]
                })
                .collect();
            crate::cli::table::print(
                &["id", "name", "works"],
                &records,
                &[
                    crate::cli::table::Align::Right,
                    crate::cli::table::Align::Left,
                    crate::cli::table::Align::Right,
                ],
            );
            println!("{total} cloud playlist(s) in total");
        } else {
            for playlist in cloud {
                println!(
                    "[cloud {}] {}  ({} works, {total} total)",
                    playlist.id, playlist.name, playlist.works_count
                );
            }
        }
    }
    Ok(())
}

/// Value parser for `--privacy`, listing the three stored visibility levels.
fn privacy_parser() -> clap::builder::ValueParser {
    crate::cli::choices(
        [
            clap::builder::PossibleValue::new("0").help("private"),
            clap::builder::PossibleValue::new("1").help("unlisted"),
            clap::builder::PossibleValue::new("2").help("public"),
        ],
        |raw: &str| {
            let value = raw.trim();
            crate::domain::models::Privacy::from_i64(
                value
                    .parse::<i64>()
                    .map_err(|_| format!("privacy must be 0, 1 or 2, got `{value}`"))?,
            )
            .map(|privacy| privacy as i64)
            .ok_or_else(|| format!("privacy must be 0, 1 or 2, got `{value}`"))
        },
    )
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
    let mut missing = Vec::new();
    for id in works {
        match ctx.resolve_local(id).await {
            Ok(local_id) => local_ids.push(local_id),
            // Playlists may reference works that were never downloaded; the
            // caller is expected to register them first, so collect them and
            // report a single actionable message instead of failing mid-way.
            Err(_) => missing.push(id),
        }
    }
    if !missing.is_empty() {
        let list = missing
            .iter()
            .map(|id| crate::cli::label(*id))
            .collect::<Vec<_>>()
            .join(" ");
        anyhow::bail!(
            "these works are not in the local library: {list}\n\
             run `asmrone-master dl get {list}` or `asmrone-master info {list}` first"
        );
    }
    let added = {
        let mut db = ctx.db.lock().await;
        db.add_playlist_works(playlist_id, &local_ids)?
    };
    println!("local playlist {playlist_id}: added {added} work(s)");
    Ok(())
}

async fn remove(ctx: &AppContext, ids: Vec<i64>, cloud: bool) -> Result<()> {
    if cloud {
        for &id in &ids {
            let remote = {
                let db = ctx.db.lock().await;
                db.get_playlist(&id.to_string())?.remote_id
            };
            let Some(remote) = remote else {
                println!("playlist {id}: no cloud id, skipping");
                continue;
            };
            ctx.api.delete_playlist(&remote).await?;
            println!("cloud playlist {remote}: deleted");
        }
    }
    let removed = {
        let mut db = ctx.db.lock().await;
        db.remove_playlists(&ids)?
    };
    println!("removed {removed} local playlist(s)");
    Ok(())
}

async fn works(
    ctx: &AppContext,
    identifier: String,
    cloud: bool,
    page: u32,
    page_size: u32,
) -> Result<()> {
    if cloud {
        let resolved = alias(ctx, &identifier);
        let remote = if resolved != identifier {
            Some(resolved)
        } else {
            let db = ctx.db.lock().await;
            db.get_playlist(&identifier).ok().and_then(|p| p.remote_id)
        };
        let Some(remote) = remote else {
            anyhow::bail!(
                "playlist `{identifier}` has no cloud id; use its cloud id directly \
                 or add an entry under [playlist_aliases]"
            );
        };
        let page = ctx.api.playlist_works(&remote, page, page_size).await?;
        let rows: Vec<crate::cli::browse::WorkRow> = page
            .works
            .iter()
            .filter_map(crate::cli::browse::WorkRow::from_value)
            .collect();
        crate::cli::browse::print_rows(&rows, ctx.pretty);
        println!("\n{} work(s) in total", page.total_count);
        return Ok(());
    }
    let playlist = {
        let db = ctx.db.lock().await;
        db.get_playlist(&identifier).map_err(|err| {
            if ctx.config.playlist_aliases.contains_key(&identifier) {
                anyhow::anyhow!("`{identifier}` is a cloud playlist alias; add --cloud to read it")
            } else {
                err.into()
            }
        })?
    };
    let works = {
        let db = ctx.db.lock().await;
        db.playlist_works(playlist.id)?
    };
    println!("{} ({}, {} works)", playlist.name, playlist.id, works.len());
    if ctx.pretty {
        let records: Vec<Vec<String>> = works
            .iter()
            .map(|work| {
                let label = crate::domain::id::id_to_source_name(work.id)
                    .unwrap_or_else(|_| work.id.to_string());
                let title = if work.title.is_empty() {
                    work.remote_id
                        .map(|id| format!("#{id}"))
                        .unwrap_or_else(|| work.id.to_string())
                } else {
                    work.title.clone()
                };
                vec![
                    label,
                    work.total_size.to_string(),
                    title,
                    if work.stored { "stored" } else { "" }.to_string(),
                ]
            })
            .collect();
        crate::cli::table::print(
            &["name", "size", "title", "stored"],
            &records,
            &[
                crate::cli::table::Align::Left,
                crate::cli::table::Align::Right,
                crate::cli::table::Align::Left,
                crate::cli::table::Align::Left,
            ],
        );
        return Ok(());
    }
    for work in works {
        let label =
            crate::domain::id::id_to_source_name(work.id).unwrap_or_else(|_| work.id.to_string());
        println!(
            "{:<10} {:>6}  {}{}",
            label,
            work.total_size,
            if work.title.is_empty() {
                work.remote_id
                    .map(|id| format!("#{id}"))
                    .unwrap_or_else(|| work.id.to_string())
            } else {
                work.title.clone()
            },
            if work.stored { "  [stored]" } else { "" }
        );
    }
    Ok(())
}

async fn drop_works(
    ctx: &AppContext,
    identifier: String,
    works: Vec<i64>,
    push: bool,
) -> Result<()> {
    let playlist = {
        let db = ctx.db.lock().await;
        db.get_playlist(&identifier)?
    };
    let mut local_ids = Vec::with_capacity(works.len());
    for id in works {
        local_ids.push(ctx.resolve_local(id).await?);
    }
    let removed = {
        let mut db = ctx.db.lock().await;
        db.remove_playlist_works(playlist.id, &local_ids)?
    };
    println!("local playlist {}: removed {removed} work(s)", playlist.id);
    if push {
        let remote = playlist
            .remote_id
            .as_deref()
            .context("playlist has no cloud id; create it with `--push` first")?;
        ctx.api.remove_playlist_works(remote, &local_ids).await?;
        println!(
            "cloud playlist {remote}: removed {} work(s)",
            local_ids.len()
        );
    }
    Ok(())
}
