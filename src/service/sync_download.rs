use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::Semaphore;

use crate::domain::filter::FilenameFilter;
use crate::domain::id::source_to_id;
use crate::domain::models::WorkInfo;
use crate::service::api::ApiClient;
use crate::service::download::{FileDownloader, Outcome, Overwrite, ProgressFn};
use crate::service::error::{Result, ServiceError};
use crate::service::tracks::{TrackFile, flatten_tracks, recovery_records, select_downloadable};
use crate::storage::db::{Database, TagStrategy};
use crate::storage::files::FileManager;

/// User-selected download policy, derived from CLI flags and config.
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub overwrite: Overwrite,
    pub fetch_cover: bool,
    pub concurrency: usize,
    pub tag_strategy: TagStrategy,
    pub tag_filter: BTreeSet<String>,
    /// Bypass the "already on disk" short circuit.
    pub force: bool,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            overwrite: Overwrite::Skip,
            fetch_cover: false,
            concurrency: 4,
            tag_strategy: TagStrategy::CommonOnly,
            tag_filter: BTreeSet::new(),
            force: false,
        }
    }
}

/// Summary of one work's download attempt.
#[derive(Debug, Clone, Default)]
pub struct DownloadReport {
    pub remote_id: i64,
    pub local_id: Option<i64>,
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: Vec<String>,
    pub skipped_reason: Option<String>,
}

impl DownloadReport {
    pub fn is_ok(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Orchestrates a full download: metadata, track tree, files, cover, recovery.
pub struct Downloader {
    api: Arc<ApiClient>,
    files: FileManager,
    db: Arc<tokio::sync::Mutex<Database>>,
    options: DownloadOptions,
    filters: Vec<FilenameFilter>,
    progress: Option<ProgressFn>,
}

impl Downloader {
    pub fn new(
        api: Arc<ApiClient>,
        files: FileManager,
        db: Arc<tokio::sync::Mutex<Database>>,
        options: DownloadOptions,
        filters: Vec<FilenameFilter>,
        progress: Option<ProgressFn>,
    ) -> Self {
        Self {
            api,
            files,
            db,
            options,
            filters,
            progress,
        }
    }

    /// Download a single work into the configured download directory.
    pub async fn download(&self, remote_id: i64) -> Result<DownloadReport> {
        let mut report = DownloadReport {
            remote_id,
            ..DownloadReport::default()
        };

        let info = self.api.work(remote_id).await?;
        let local_id = source_to_id(&info.source_id)
            .ok_or_else(|| ServiceError::Api(format!("invalid source id `{}`", info.source_id)))?;
        report.local_id = Some(local_id);

        let should_download = {
            let mut db = self.db.lock().await;
            db.upsert_work(&info, self.options.tag_strategy, &self.options.tag_filter)?
                .should_download
        };
        if !should_download {
            report.skipped_reason = Some("blocked by tag filter".into());
            return Ok(report);
        }

        if !self.options.force
            && let Some(exists) = self
                .files
                .locate(local_id, crate::storage::files::Location::Download)?
        {
            // A work directory can exist while still being incomplete: an
            // interrupted run leaves finished files plus `.part` remnants.
            // Resume only the missing pieces instead of skipping wholesale.
            if exists == crate::storage::files::Location::Download
                && let Some(report) = self.resume_incomplete(remote_id, local_id).await?
            {
                return Ok(report);
            }
            report.skipped_reason = Some(format!("already present in {}", exists.as_str()));
            return Ok(report);
        }

        let raw_tracks = self.api.tracks(remote_id).await?;
        let tracks = flatten_tracks(&raw_tracks, &self.filters);
        let selected = select_downloadable(&tracks)?;

        {
            let mut db = self.db.lock().await;
            db.save_recovery(local_id, recovery_records(&selected))?;
        }

        let work_dir = self
            .files
            .work_path(local_id, crate::storage::files::Location::Download)?;
        std::fs::create_dir_all(&work_dir).map_err(|err| ServiceError::Io {
            path: work_dir.display().to_string(),
            source: err,
        })?;

        self.download_files(&selected, &work_dir, &mut report).await;

        if self.options.fetch_cover
            && let Err(err) = self.download_cover(remote_id, &work_dir).await
        {
            report.failed.push(format!("cover.jpg: {err}"));
        }
        Ok(report)
    }

    /// Resume a partially downloaded work, returning `None` when it is complete.
    ///
    /// Uses the persisted recovery records to learn which files belong to the
    /// work, then treats any missing or `.part` file as still needed. Finished
    /// files are left alone so an interrupted run picks up where it stopped.
    async fn resume_incomplete(
        &self,
        remote_id: i64,
        local_id: i64,
    ) -> Result<Option<DownloadReport>> {
        let records = {
            let db = self.db.lock().await;
            db.load_recovery(local_id)?
        };
        let Some(records) = records else {
            return Ok(None);
        };
        let work_dir = self
            .files
            .work_path(local_id, crate::storage::files::Location::Download)?;
        let mut missing = Vec::new();
        for record in records.iter().filter(|record| record.should_download) {
            let target = work_dir.join(&record.path);
            let partial = crate::service::download::partial_path(&target);
            if !target.is_file() || partial.exists() {
                missing.push(TrackFile {
                    relative: PathBuf::from(&record.path),
                    url: record.url.clone(),
                    file_id: record.file_id,
                    order: 1,
                });
            }
        }
        if missing.is_empty() {
            return Ok(None);
        }
        let mut report = DownloadReport {
            remote_id,
            local_id: Some(local_id),
            ..DownloadReport::default()
        };
        self.download_files(&missing, &work_dir, &mut report).await;
        Ok(Some(report))
    }

    async fn download_files(
        &self,
        files: &[TrackFile],
        work_dir: &std::path::Path,
        report: &mut DownloadReport,
    ) {
        let to_fetch: Vec<&TrackFile> = files.iter().filter(|file| file.order >= 1).collect();
        let downloader = FileDownloader::new(self.api_transport(), self.options.overwrite);
        let semaphore = Arc::new(Semaphore::new(self.options.concurrency.max(1)));
        let mut tasks = Vec::new();
        for file in to_fetch {
            let downloader = &downloader;
            let target = work_dir.join(&file.relative);
            let url = file.url.clone();
            let relative = file.relative.clone();
            let progress = self.progress.clone();
            let semaphore = semaphore.clone();
            tasks.push(async move {
                let _permit = semaphore.acquire().await.expect("semaphore open");
                let outcome = downloader.download(&url, &target, None, progress).await;
                (relative, outcome)
            });
        }
        let results = futures_util::future::join_all(tasks).await;
        for (relative, outcome) in results {
            match outcome {
                Ok(Outcome::Downloaded) => report.downloaded += 1,
                Ok(Outcome::Skipped) => report.skipped += 1,
                Ok(Outcome::RangeRejected) => {
                    report.failed.push(relative.display().to_string());
                }
                Err(err) => report.failed.push(format!("{}: {err}", relative.display())),
            }
        }
    }

    async fn download_cover(&self, remote_id: i64, work_dir: &std::path::Path) -> Result<()> {
        let bytes = self.api.cover(remote_id).await?;
        let target = work_dir.join("cover.jpg");
        tokio::fs::write(&target, bytes)
            .await
            .map_err(|err| ServiceError::Io {
                path: target.display().to_string(),
                source: err,
            })
    }

    /// Borrow the API transport for the file downloader.
    fn api_transport(&self) -> crate::service::transport::Transport {
        self.api.transport_handle()
    }

    /// Download a work's files, updating metadata only (no file transfer).
    pub async fn refresh(&self, remote_id: i64) -> Result<Vec<TrackFile>> {
        let info = self.api.work(remote_id).await?;
        let local_id = source_to_id(&info.source_id)
            .ok_or_else(|| ServiceError::Api(format!("invalid source id `{}`", info.source_id)))?;
        {
            let mut db = self.db.lock().await;
            db.upsert_work(&info, self.options.tag_strategy, &self.options.tag_filter)?;
        }
        let raw_tracks = self.api.tracks(remote_id).await?;
        let tracks = flatten_tracks(&raw_tracks, &self.filters);
        let selected = select_downloadable(&tracks)?;
        {
            let mut db = self.db.lock().await;
            db.save_recovery(local_id, recovery_records(&selected))?;
        }
        Ok(selected)
    }
}

/// Persist a work's metadata without downloading any files.
pub async fn record_work(
    db: &mut Database,
    info: &WorkInfo,
    strategy: TagStrategy,
    tag_filter: &BTreeSet<String>,
) -> Result<i64> {
    Ok(db.upsert_work(info, strategy, tag_filter)?.local_id)
}

/// Resolve a work directory for later playback or inspection.
pub fn work_directory(files: &FileManager, local_id: i64) -> Result<Option<PathBuf>> {
    let location = files.locate(local_id, crate::storage::files::Location::Storage)?;
    Ok(location
        .map(|location| files.work_path(local_id, location))
        .transpose()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_defaults_to_ok() {
        let report = DownloadReport::default();
        assert!(report.is_ok());
        assert_eq!(report.downloaded, 0);
    }

    #[test]
    fn report_with_failure_is_not_ok() {
        let report = DownloadReport {
            failed: vec!["a.mp3".into()],
            ..DownloadReport::default()
        };
        assert!(!report.is_ok());
    }
}
