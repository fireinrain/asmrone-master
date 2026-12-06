use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Args;

use crate::cli::context::AppContext;
use crate::domain::filename::sanitize_filename;
use crate::player::app::find_image;
use crate::player::app::{PlayerApp, PlayerOptions};
use crate::player::engine::Track;
use crate::player::remote::{RemoteCache, cache_dir};
use crate::player::scan::scan_tracks;
use crate::service::tracks::{TrackFile, flatten_tracks, select_downloadable};

#[derive(Debug, Args)]
pub struct PlayerArgs {
    /// Work id to play; accepts RJ/VJ/BJ codes and remote ids.
    #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
    pub id: Option<i64>,

    /// Play audio files from this directory instead of a stored work.
    #[arg(long, value_name = "DIR", conflicts_with = "id")]
    pub dir: Option<PathBuf>,

    /// Override the title shown in the header.
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Do not try to render cover art, even when a terminal supports it.
    #[arg(long)]
    pub no_cover: bool,
}

pub async fn run(ctx: &AppContext, args: PlayerArgs) -> Result<()> {
    if !std::io::stdout().is_terminal() {
        anyhow::bail!(
            "the player needs an interactive terminal; run it directly instead of piping output"
        );
    }

    let (tracks, cover, work_title) = match resolve_source(ctx, &args).await? {
        Source::Local { root, work_title } => {
            let tracks = scan_tracks(&root)?;
            let cover = find_image(&root);
            let title = args.title.clone().or(work_title);
            (tracks, cover, title)
        }
        Source::Remote {
            remote_id,
            work_title,
            cover,
        } => {
            let tracks = remote_tracks(ctx, remote_id).await?;
            let title = args.title.clone().or(Some(work_title));
            (tracks, cover, title)
        }
    };

    if tracks.is_empty() {
        anyhow::bail!("no playable audio files found for this work");
    }

    let cache = RemoteCache::new(ctx.api.transport_handle())?;
    let options = PlayerOptions {
        cover,
        work_title,
        show_cover: !args.no_cover,
    };
    let mut app = PlayerApp::new(tracks, options)
        .context("cannot start the audio player")?
        .with_cache(cache);
    app.run().context("the player stopped unexpectedly")
}

enum Source {
    Local {
        root: PathBuf,
        work_title: Option<String>,
    },
    Remote {
        remote_id: i64,
        work_title: String,
        cover: Option<PathBuf>,
    },
}

/// Decide whether to play a directory, a downloaded work, or a remote work.
async fn resolve_source(ctx: &AppContext, args: &PlayerArgs) -> Result<Source> {
    if let Some(dir) = &args.dir {
        let root = if dir.is_absolute() {
            dir.clone()
        } else {
            std::env::current_dir()
                .context("cannot determine the current directory")?
                .join(dir)
        };
        return Ok(Source::Local {
            root,
            work_title: args.title.clone(),
        });
    }

    let id = args
        .id
        .context("pass a work id or --dir to start the player")?;
    if let Ok(local_id) = ctx.resolve_local(id).await
        && let Ok(root) = ctx.work_dir(local_id)
        && root.is_dir()
    {
        let title = stored_title(ctx, local_id).await;
        return Ok(Source::Local {
            root,
            work_title: title,
        });
    }

    let remote_id = remote_id_for(ctx, id).await?;
    let info = ctx.api.work(remote_id).await?;
    let work_title = if info.title.is_empty() {
        crate::cli::label(remote_id)
    } else {
        info.title.clone()
    };
    let cover = if args.no_cover {
        None
    } else {
        fetch_cover(ctx, remote_id).await
    };
    Ok(Source::Remote {
        remote_id,
        work_title,
        cover,
    })
}

/// Build streamable tracks for a work that is not on disk yet.
///
/// Files are cached under the application cache directory, so the next
/// session starts instantly and interrupted transfers resume.
async fn remote_tracks(ctx: &AppContext, remote_id: i64) -> Result<Vec<Track>> {
    let raw = ctx.api.tracks(remote_id).await?;
    let files = flatten_tracks(&raw, &ctx.filters);
    let selected = select_downloadable(&files)?;
    let root = cache_dir(&ctx.paths.cache_dir(), remote_id);
    let usable: Vec<_> = selected
        .into_iter()
        .filter(|file| file.order >= 1)
        .collect();
    let subtitles: Vec<_> = usable
        .iter()
        .filter(|file| is_subtitle(&file.relative))
        .cloned()
        .collect();
    let mut tracks = Vec::new();
    for file in usable.iter().filter(|file| file.is_media()) {
        let name = file
            .relative
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("{:?}", file.file_id));
        let cache_path = root.join(&file.relative);
        let title = Path::new(&name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| sanitize_filename(&name));
        let subtitle = match_subtitle(&file.relative, &subtitles);
        tracks.push(Track {
            path: cache_path,
            title,
            duration: None,
            lyrics: subtitle.map(|sub| root.join(&sub.relative)),
            remote_url: Some(file.url.clone()),
            lyrics_url: subtitle.map(|sub| sub.url.clone()),
        });
    }
    Ok(tracks)
}

fn is_subtitle(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("vtt"))
        .unwrap_or(false)
}

/// Pair an audio file with the subtitle sharing its stem.
fn match_subtitle<'a>(audio: &Path, subtitles: &'a [TrackFile]) -> Option<&'a TrackFile> {
    let stem = audio.file_stem()?.to_string_lossy().to_string();
    subtitles.iter().find(|sub| {
        sub.relative
            .file_stem()
            .map(|sub_stem| sub_stem.to_string_lossy() == stem)
            .unwrap_or(false)
    })
}

/// Download the cover into the cache so the player can show it.
async fn fetch_cover(ctx: &AppContext, remote_id: i64) -> Option<PathBuf> {
    let target = cache_dir(&ctx.paths.cache_dir(), remote_id).join("cover.jpg");
    if target.is_file() {
        return Some(target);
    }
    let bytes = ctx.api.cover(remote_id).await.ok()?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    std::fs::write(&target, bytes).ok()?;
    Some(target)
}

/// Accept both a remote id and a local RJ id, resolving to the remote form.
async fn remote_id_for(ctx: &AppContext, id: i64) -> Result<i64> {
    crate::cli::dl::remote_id_for(ctx, id).await
}

/// Read the stored title for a work that is already in the catalog.
async fn stored_title(ctx: &AppContext, local_id: i64) -> Option<String> {
    let db = ctx.db.lock().await;
    let work = db.get_work(local_id).ok().flatten()?;
    Some(work.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track_file(relative: &str, url: &str) -> TrackFile {
        TrackFile {
            relative: PathBuf::from(relative),
            url: url.to_string(),
            file_id: None,
            order: 1,
            size: None,
        }
    }

    #[test]
    fn subtitles_pair_by_stem() {
        let subtitles = vec![
            track_file("01 - intro.vtt", "https://example.test/a.vtt"),
            track_file("02 - main.vtt", "https://example.test/b.vtt"),
        ];
        let first = match_subtitle(Path::new("01 - intro.mp3"), &subtitles).expect("paired");
        assert_eq!(first.url, "https://example.test/a.vtt");
        let second = match_subtitle(Path::new("02 - main.flac"), &subtitles).expect("paired");
        assert_eq!(second.url, "https://example.test/b.vtt");
        assert!(match_subtitle(Path::new("03 - outro.mp3"), &subtitles).is_none());
    }

    #[test]
    fn only_vtt_files_count_as_subtitles() {
        assert!(is_subtitle(Path::new("a.vtt")));
        assert!(is_subtitle(Path::new("a.VTT")));
        assert!(!is_subtitle(Path::new("a.lrc")));
        assert!(!is_subtitle(Path::new("a.mp3")));
    }
}
