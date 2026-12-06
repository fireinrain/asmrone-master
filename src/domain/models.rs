use serde::{Deserialize, Serialize};

use crate::domain::error::{DomainError, Result};

/// Listening progress values accepted by the asmr.one review API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Progress {
    Marked,
    Listening,
    Listened,
    Replay,
    Postponed,
}

impl Progress {
    /// Every stored progress value, in the order shell completion should list them.
    pub const ALL: [Progress; 5] = [
        Progress::Marked,
        Progress::Listening,
        Progress::Listened,
        Progress::Replay,
        Progress::Postponed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Progress::Marked => "marked",
            Progress::Listening => "listening",
            Progress::Listened => "listened",
            Progress::Replay => "replay",
            Progress::Postponed => "postponed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "marked" => Some(Progress::Marked),
            "listening" => Some(Progress::Listening),
            "listened" => Some(Progress::Listened),
            "replay" => Some(Progress::Replay),
            "postponed" => Some(Progress::Postponed),
            _ => None,
        }
    }
}

/// Playlist visibility, matching the numeric values the API expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Privacy {
    Private = 0,
    NonPublic = 1,
    Public = 2,
}

impl Privacy {
    pub fn from_i64(value: i64) -> Option<Self> {
        match value {
            0 => Some(Privacy::Private),
            1 => Some(Privacy::NonPublic),
            2 => Some(Privacy::Public),
            _ => None,
        }
    }
}

/// A voice actor attached to a work.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceActor {
    pub id: String,
    pub name: String,
}

/// A tag as delivered by the work endpoint, including vote metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkTag {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub upvote: i64,
    #[serde(default)]
    pub downvote: i64,
    #[serde(default, rename = "myVote")]
    pub my_vote: i64,
    #[serde(default, rename = "voteRank")]
    pub vote_rank: Option<i64>,
    #[serde(default, rename = "voteStatus")]
    pub vote_status: i64,
    #[serde(default)]
    pub i18n: Option<serde_json::Value>,
}

impl WorkTag {
    /// The resolved vote rank, falling back to `upvote - downvote`.
    pub fn rank(&self) -> i64 {
        self.vote_rank.unwrap_or(self.upvote - self.downvote)
    }

    /// A localized name for `locale` (`zh-cn`, `ja-jp`, `en-us`), if present.
    pub fn localized_name(&self, locale: &str) -> Option<String> {
        let i18n = self.i18n.as_ref()?;
        i18n.get(locale)?.get("name")?.as_str().map(str::to_string)
    }
}

/// Full work details returned by `work/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkInfo {
    pub id: i64,
    #[serde(rename = "source_id")]
    pub source_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub nsfw: bool,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub price: i64,
    #[serde(default)]
    pub dl_count: i64,
    #[serde(default)]
    pub has_subtitle: bool,
    #[serde(default)]
    pub vas: Vec<VoiceActor>,
    #[serde(default)]
    pub tags: Vec<WorkTag>,
    #[serde(default, rename = "rate_average_2dp")]
    pub rate_average: Option<f64>,
    #[serde(default, rename = "review_count")]
    pub review_count: Option<i64>,
    /// The raw payload is preserved for fields we do not model explicitly.
    #[serde(flatten)]
    pub raw: serde_json::Value,
}

/// A playlist as returned by the playlist listing endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub works_count: i64,
    #[serde(default)]
    pub privacy: i64,
    #[serde(default, rename = "latestWorkID")]
    pub latest_work_id: Option<i64>,
}

/// One downloadable file described by a recovery record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecoverRecord {
    pub path: String,
    pub url: String,
    pub should_download: bool,
    #[serde(default, rename = "fileId")]
    pub file_id: Option<i64>,
    /// Size in bytes as reported by the track listing, when known.
    #[serde(default)]
    pub size: Option<i64>,
}

/// Normalize and validate a batch of recovery records.
///
/// Paths must stay inside the work directory and be unique; URLs must be
/// non-empty; file ids, when present, must be positive.
pub fn validate_recovery(records: Vec<RecoverRecord>) -> Result<Vec<RecoverRecord>> {
    let mut seen = std::collections::HashSet::new();
    let mut normalized = Vec::with_capacity(records.len());
    for mut record in records {
        if record.path.is_empty() {
            return Err(DomainError::InvalidRecoverRecord(
                "path must be non-empty".into(),
            ));
        }
        let normalized_path = record.path.replace('\\', "/");
        let has_windows_drive = {
            let bytes = normalized_path.as_bytes();
            bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
        };
        if normalized_path.starts_with('/')
            || has_windows_drive
            || normalized_path == "."
            || normalized_path
                .split('/')
                .any(|component| component == "..")
        {
            return Err(DomainError::InvalidRecoverRecord(format!(
                "path `{}` escapes the work directory",
                record.path
            )));
        }
        let path = normalized_path.as_str();
        if !seen.insert(path.to_string()) {
            return Err(DomainError::InvalidRecoverRecord(format!(
                "duplicate path `{path}`"
            )));
        }
        if record.url.trim().is_empty() {
            return Err(DomainError::InvalidRecoverRecord(format!(
                "url for `{path}` must be non-empty"
            )));
        }
        if let Some(id) = record.file_id
            && id <= 0
        {
            return Err(DomainError::InvalidRecoverRecord(format!(
                "file id for `{path}` must be positive"
            )));
        }
        record.path = path.to_string();
        normalized.push(record);
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &str) -> RecoverRecord {
        RecoverRecord {
            path: path.into(),
            url: "https://example.com/file".into(),
            should_download: true,
            file_id: Some(1),
            size: Some(1024),
        }
    }

    #[test]
    fn accepts_valid_records() {
        let records = vec![record("a.mp3"), record("sub/b.flac")];
        let normalized = validate_recovery(records).expect("valid");
        assert_eq!(normalized.len(), 2);
    }

    #[test]
    fn rejects_escaping_paths() {
        assert!(validate_recovery(vec![record("../escape.mp3")]).is_err());
        assert!(validate_recovery(vec![record("/abs/path.mp3")]).is_err());
        assert!(validate_recovery(vec![record("C:\\temp\\a.mp3")]).is_err());
        assert!(validate_recovery(vec![record(".")]).is_err());
    }

    #[test]
    fn normalizes_backslashes() {
        let normalized = validate_recovery(vec![record("sub\\a.mp3")]).expect("valid");
        assert_eq!(normalized[0].path, "sub/a.mp3");
    }

    #[test]
    fn deserializes_recovery_payload() {
        let json = r#"{"path":"a.mp3","url":"https://x/y","should_download":true,"fileId":7}"#;
        let parsed: RecoverRecord = serde_json::from_str(json).expect("valid json");
        assert_eq!(parsed.file_id, Some(7));
        assert!(parsed.should_download);
    }

    #[test]
    fn rejects_duplicates_and_bad_ids() {
        assert!(validate_recovery(vec![record("a.mp3"), record("a.mp3")]).is_err());
        let mut bad = record("a.mp3");
        bad.file_id = Some(0);
        assert!(validate_recovery(vec![bad]).is_err());
    }

    #[test]
    fn progress_round_trip() {
        assert_eq!(Progress::parse("listening"), Some(Progress::Listening));
        assert_eq!(Progress::Marked.as_str(), "marked");
    }
}
