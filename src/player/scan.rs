use std::path::{Path, PathBuf};

use crate::domain::lrc::Lyrics;
use crate::domain::vtt::vtt_to_lrc;
use crate::player::engine::Track;
use crate::player::error::{PlayerError, Result};

/// Audio extensions the player will queue, mirroring the original project.
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "m4a", "flac", "wma", "mp4", "mkv", "avi", "wmv",
];

/// Lyric file suffixes checked next to each audio file.
const LYRIC_SUFFIXES: &[&str] = &[".lrc", ".vtt", ".mp3.vtt", ".wav.vtt"];

/// Pause between two cues that clears the lyric window, in milliseconds.
const VTT_GAP_THRESHOLD_MS: i64 = 2_000;

/// True when a path looks like a playable audio file.
pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Find the lyric file paired with an audio file.
///
/// Lookup order matches the original project: `<stem>.lrc`, `<stem>.vtt`,
/// then the full name plus `.vtt` (as in `song.mp3.vtt`).
pub fn find_lyrics(audio: &Path) -> Option<PathBuf> {
    let stem = audio.file_name()?.to_str()?;
    let stem = Path::new(stem).file_stem()?.to_str()?;
    let dir = audio.parent()?;
    for suffix in LYRIC_SUFFIXES {
        let candidate = dir.join(format!("{stem}{suffix}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let full = dir.join(format!("{}.vtt", audio.file_name()?.to_str()?));
    if full.is_file() {
        return Some(full);
    }
    None
}

/// Recursively collect playable tracks under a directory, sorted by path.
pub fn scan_tracks(root: &Path) -> Result<Vec<Track>> {
    if !root.is_dir() {
        return Err(PlayerError::Io {
            path: root.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "directory does not exist"),
        });
    }
    let mut paths = Vec::new();
    collect(root, &mut paths)?;
    paths.sort();
    let mut tracks = Vec::with_capacity(paths.len());
    for path in paths {
        let lyrics = find_lyrics(&path);
        tracks.push(Track {
            title: path
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string()),
            path,
            duration: None,
            lyrics,
            remote_url: None,
            lyrics_url: None,
        });
    }
    Ok(tracks)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|err| PlayerError::Io {
        path: dir.display().to_string(),
        source: err,
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| PlayerError::Io {
            path: dir.display().to_string(),
            source: err,
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out)?;
        } else if is_audio(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// Load lyrics for a track, converting WebVTT into LRC when needed.
///
/// A missing or unreadable lyric file is not an error: the player simply
/// shows an empty lyric pane.
pub fn load_lyrics(path: &Path, total_time_ms: i64) -> Option<Lyrics> {
    let content = std::fs::read_to_string(path).ok()?;
    let is_vtt = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".vtt");
    let lrc = if is_vtt {
        vtt_to_lrc(&content, VTT_GAP_THRESHOLD_MS)
    } else {
        content
    };
    let lyrics = Lyrics::parse(&lrc, total_time_ms);
    (!lyrics.is_empty()).then_some(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("asmrone-scan-{name}-{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        fs::create_dir_all(&root).expect("mkdir");
        root
    }

    #[test]
    fn detects_audio_extensions() {
        assert!(is_audio(Path::new("a.mp3")));
        assert!(is_audio(Path::new("a.FLAC")));
        assert!(!is_audio(Path::new("a.lrc")));
        assert!(!is_audio(Path::new("a.txt")));
    }

    #[test]
    fn finds_lrc_before_vtt() {
        let root = temp_root("lyrics");
        fs::write(root.join("song.mp3"), b"").expect("write");
        fs::write(root.join("song.lrc"), b"[00:00.00]a").expect("write");
        fs::write(root.join("song.vtt"), b"WEBVTT").expect("write");
        let found = find_lyrics(&root.join("song.mp3")).expect("lyrics");
        assert!(found.ends_with("song.lrc"));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn finds_extension_appended_vtt() {
        let root = temp_root("vtt");
        fs::write(root.join("song.mp3"), b"").expect("write");
        fs::write(root.join("song.mp3.vtt"), b"WEBVTT").expect("write");
        let found = find_lyrics(&root.join("song.mp3")).expect("lyrics");
        assert!(found.ends_with("song.mp3.vtt"));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn scans_nested_directories_in_order() {
        let root = temp_root("nested");
        fs::create_dir_all(root.join("sub")).expect("mkdir");
        fs::write(root.join("b.mp3"), b"").expect("write");
        fs::write(root.join("sub/a.flac"), b"").expect("write");
        let tracks = scan_tracks(&root).expect("scan");
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "b");
        assert_eq!(tracks[1].title, "a");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_directory_is_an_error() {
        assert!(scan_tracks(Path::new("/definitely/not/here")).is_err());
    }

    #[test]
    fn loads_vtt_as_lyrics() {
        let root = temp_root("loadvtt");
        let vtt = root.join("a.vtt");
        fs::write(&vtt, "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhello\n").expect("write");
        let lyrics = load_lyrics(&vtt, 10_000).expect("lyrics");
        assert!(!lyrics.is_empty());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_lyrics_is_none() {
        assert!(load_lyrics(Path::new("/nope.lrc"), 1_000).is_none());
    }
}
