use std::path::{Path, PathBuf};

use crate::domain::filename::{is_media_file, sanitize_filename};
use crate::domain::filter::{FilenameFilter, combine_order, name_should_download};
use crate::domain::models::RecoverRecord;
use crate::service::error::{Result, ServiceError};

/// A file discovered in the track tree, with its resolved download order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackFile {
    /// Path relative to the work directory.
    pub relative: PathBuf,
    pub url: String,
    pub file_id: Option<i64>,
    /// `1` downloads, `0` never, `>= 2` only as a fallback.
    pub order: u32,
    /// Server-reported size in bytes, when the endpoint provided one.
    pub size: Option<i64>,
}

impl TrackFile {
    pub fn should_download(&self, threshold: u32) -> bool {
        self.order >= 1 && self.order <= threshold
    }

    pub fn is_media(&self) -> bool {
        is_media_file(&self.relative)
    }
}

/// Recursively flatten the `tracks/{id}` JSON tree into relative file paths.
///
/// Folder titles become path components; every component is sanitized so the
/// result is safe on Windows. Parent and child orders are combined with
/// [`combine_order`] so a filtered folder also filters its contents.
pub fn flatten_tracks(tracks: &[serde_json::Value], filters: &[FilenameFilter]) -> Vec<TrackFile> {
    let mut out = Vec::new();
    walk(tracks, Path::new(""), 1, filters, &mut out);
    out
}

fn walk(
    tracks: &[serde_json::Value],
    prefix: &Path,
    parent_order: u32,
    filters: &[FilenameFilter],
    out: &mut Vec<TrackFile>,
) {
    for track in tracks {
        let kind = track
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("file");
        let title = track
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let safe = sanitize_filename(title);
        if safe.is_empty() {
            continue;
        }
        let is_folder = kind == "folder";
        let own_order = name_should_download(filters, title, is_folder);
        let order = combine_order(parent_order, own_order);
        let path = prefix.join(&safe);
        if is_folder {
            if let Some(children) = track.get("children").and_then(|value| value.as_array()) {
                walk(children, &path, order, filters, out);
            }
            continue;
        }
        let Some(url) = track
            .get("mediaDownloadUrl")
            .and_then(|value| value.as_str())
        else {
            continue;
        };
        let file_id = track
            .get("hash")
            .and_then(|value| value.as_str())
            .and_then(|hash| hash.rsplit('/').next())
            .and_then(|id| id.parse::<i64>().ok());
        let size = track.get("size").and_then(serde_json::Value::as_i64);
        out.push(TrackFile {
            relative: path,
            url: url.to_string(),
            file_id,
            order,
            size,
        });
    }
}

/// Pick the effective order threshold and mark which files to download.
///
/// Faithful to the Python `apply_filename_filter`: relax fallback rules in
/// ascending order until at least one media file qualifies. Errors when the
/// work contains no downloadable audio at all.
pub fn select_downloadable(files: &[TrackFile]) -> Result<Vec<TrackFile>> {
    let mut orders: Vec<u32> = files
        .iter()
        .map(|file| file.order)
        .filter(|o| *o >= 1)
        .collect();
    orders.sort_unstable();
    orders.dedup();
    let mut threshold = 0u32;
    let mut found = false;
    for order in orders {
        threshold = order;
        if files
            .iter()
            .any(|file| file.should_download(order) && file.is_media())
        {
            found = true;
            break;
        }
    }
    if !found {
        return Err(ServiceError::Download(
            "no audio file found to download".into(),
        ));
    }
    let mut selected = Vec::with_capacity(files.len());
    for file in files {
        let mut file = file.clone();
        file.order = u32::from(file.should_download(threshold));
        selected.push(file);
    }
    Ok(selected)
}

/// Build recovery records for persistence and later resumption.
pub fn recovery_records(files: &[TrackFile]) -> Vec<RecoverRecord> {
    files
        .iter()
        .map(|file| RecoverRecord {
            path: file.relative.to_string_lossy().replace('\\', "/"),
            url: file.url.clone(),
            should_download: file.order >= 1,
            file_id: file.file_id,
            size: file.size,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::filter::{FilterKind, FilterRange};
    use serde_json::json;

    fn filters() -> Vec<FilenameFilter> {
        vec![
            FilenameFilter::new(
                "効果音なし",
                FilterKind::Exclude,
                FilterRange::Directory,
                true,
                false,
                false,
                1,
            )
            .expect("valid"),
            FilenameFilter::new(
                ".*\\.wav$",
                FilterKind::Exclude,
                FilterRange::File,
                true,
                false,
                true,
                1,
            )
            .expect("valid"),
        ]
    }

    #[test]
    fn flattens_nested_folders() {
        let tracks = vec![json!({
            "type": "folder",
            "title": "Disc 1",
            "children": [
                { "type": "file", "title": "01.mp3", "mediaDownloadUrl": "https://x/1", "hash": "sha/11" },
                { "type": "file", "title": "02.mp3", "mediaDownloadUrl": "https://x/2", "hash": "sha/12" }
            ]
        })];
        let files = flatten_tracks(&tracks, &[]);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].relative, PathBuf::from("Disc 1/01.mp3"));
        assert_eq!(files[0].file_id, Some(11));
        assert_eq!(files[1].relative, PathBuf::from("Disc 1/02.mp3"));
    }

    #[test]
    fn sanitizes_illegal_titles() {
        let tracks = vec![json!({
            "type": "file",
            "title": "a/b:c.mp3",
            "mediaDownloadUrl": "https://x",
            "hash": "sha/1"
        })];
        let files = flatten_tracks(&tracks, &[]);
        assert_eq!(files[0].relative, PathBuf::from("a_b_c.mp3"));
    }

    #[test]
    fn excludes_matching_folders() {
        let tracks = vec![json!({
            "type": "folder",
            "title": "効果音なしver",
            "children": [
                { "type": "file", "title": "01.mp3", "mediaDownloadUrl": "https://x/1", "hash": "sha/1" }
            ]
        })];
        let files = flatten_tracks(&tracks, &filters());
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].order, 0);
    }

    #[test]
    fn prefers_mp3_and_skips_wav_when_both_exist() {
        let tracks = vec![
            json!({ "type": "file", "title": "01.mp3", "mediaDownloadUrl": "https://x/1", "hash": "sha/1" }),
            json!({ "type": "file", "title": "02.wav", "mediaDownloadUrl": "https://x/2", "hash": "sha/2" }),
        ];
        let files = flatten_tracks(&tracks, &filters());
        let selected = select_downloadable(&files).expect("ok");
        assert!(
            selected
                .iter()
                .any(|f| f.order == 1 && f.relative.ends_with("01.mp3"))
        );
        assert!(
            selected
                .iter()
                .all(|f| !(f.order >= 1 && f.relative.ends_with("02.wav")))
        );
    }

    #[test]
    fn falls_back_when_only_wav_exists() {
        let tracks = vec![json!({
            "type": "file",
            "title": "02.wav",
            "mediaDownloadUrl": "https://x/2",
            "hash": "sha/2"
        })];
        let files = flatten_tracks(&tracks, &filters());
        let selected = select_downloadable(&files).expect("fallback");
        assert!(
            selected
                .iter()
                .any(|f| f.order >= 1 && f.relative.ends_with("02.wav"))
        );
    }

    #[test]
    fn errors_when_nothing_downloadable() {
        let tracks = vec![json!({
            "type": "folder",
            "title": "効果音なしver",
            "children": [
                { "type": "file", "title": "01.mp3", "mediaDownloadUrl": "https://x/1", "hash": "sha/1" }
            ]
        })];
        let files = flatten_tracks(&tracks, &filters());
        assert!(select_downloadable(&files).is_err());
    }

    #[test]
    fn builds_recovery_records() {
        let tracks = vec![json!({
            "type": "folder",
            "title": "Disc",
            "children": [
                { "type": "file", "title": "a.mp3", "mediaDownloadUrl": "https://x/a", "hash": "sha/5" }
            ]
        })];
        let files = flatten_tracks(&tracks, &[]);
        let selected = select_downloadable(&files).expect("ok");
        let records = recovery_records(&selected);
        assert_eq!(records[0].path, "Disc/a.mp3");
        assert_eq!(records[0].file_id, Some(5));
        assert!(records[0].should_download);
    }

    #[test]
    fn skips_entries_without_url() {
        let tracks = vec![json!({ "type": "file", "title": "a.mp3", "hash": "sha/1" })];
        assert!(flatten_tracks(&tracks, &[]).is_empty());
    }
}
