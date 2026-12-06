use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Semaphore;

use crate::domain::filter::FilenameFilter;
use crate::domain::id::source_to_id;
use crate::domain::models::WorkInfo;
use crate::service::api::ApiClient;
use crate::service::download::{FileDownloader, Outcome, Overwrite, ProgressFn};
use crate::service::error::{Result, ServiceError};
use crate::service::tracks::{TrackFile, flatten_tracks, recovery_records, select_downloadable};
use crate::storage::db::{Database, TagStrategy};
use crate::storage::files::{FileManager, format_bytes};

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
    /// Maximum total library size in bytes; `0` disables the check.
    pub max_storage_bytes: u64,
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
            max_storage_bytes: 0,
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

/// A single work's projected download, produced without writing any bytes.
#[derive(Debug, Clone, Default)]
pub struct WorkEstimate {
    pub remote_id: i64,
    pub local_id: Option<i64>,
    /// Number of files that would be downloaded.
    pub files: usize,
    /// Sum of server-reported file sizes, in bytes.
    pub bytes: u64,
    /// Whether any selected file lacked a reported size, making `bytes` a
    /// lower bound rather than an exact figure.
    pub size_unknown: bool,
    /// Why this work would be skipped, when it would not be downloaded.
    pub skip_reason: Option<String>,
}

impl WorkEstimate {
    /// Whether this work contributes to the projected library growth.
    pub fn is_download(&self) -> bool {
        self.skip_reason.is_none() && self.files > 0
    }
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
    sizes_backfilled: AtomicBool,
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
            sizes_backfilled: AtomicBool::new(false),
        }
    }

    /// Estimate a single work's download without writing anything to disk.
    ///
    /// Applies the same tag filter, "already present" check and storage-budget
    /// math used by [`Downloader::download`], but performs no transfer. The
    /// result lets a caller preview a whole queue (sizes, skips, budget verdict)
    /// before committing to any download.
    ///
    /// A work whose recovery records already carry sizes is measured straight
    /// from those local rows, so resuming costs no track-listing request. Only
    /// a fresh work — or one with legacy size-less records — needs the listing.
    pub async fn estimate(&self, remote_id: i64) -> Result<WorkEstimate> {
        let mut estimate = WorkEstimate {
            remote_id,
            ..WorkEstimate::default()
        };

        let info = self.api.work(remote_id).await?;
        let local_id = source_to_id(&info.source_id)
            .ok_or_else(|| ServiceError::Api(format!("invalid source id `{}`", info.source_id)))?;
        estimate.local_id = Some(local_id);

        let should_download = crate::storage::db::tag_filter_allows(
            &info,
            self.options.tag_strategy,
            &self.options.tag_filter,
        );
        if !should_download {
            estimate.skip_reason = Some("blocked by tag filter".into());
            return Ok(estimate);
        }

        let location = if self.options.force {
            None
        } else {
            self.files
                .locate(local_id, crate::storage::files::Location::Download)?
        };
        if let Some(exists) = location
            && exists != crate::storage::files::Location::Download
        {
            estimate.skip_reason = Some(format!("already present in {}", exists.as_str()));
            return Ok(estimate);
        }

        if location.is_some() {
            let Some(missing) = self.missing_files(local_id).await? else {
                // Directory exists but the file list is unknown; fall through
                // to the track listing so the estimate is not silently zero.
                return self.estimate_from_tracks(estimate, remote_id, None).await;
            };
            if missing.is_empty() {
                estimate.skip_reason = Some("already complete on disk".into());
                return Ok(estimate);
            }
            if missing.iter().all(|file| file.size.is_some()) {
                // Sizes were persisted by an earlier download, so this costs
                // no network request at all.
                return self.finish_estimate(estimate, missing).await;
            }
            // Legacy records lack sizes; read the listing without persisting,
            // keeping a dry run free of side effects.
            let paths: std::collections::HashSet<String> = missing
                .iter()
                .map(|file| file.relative.to_string_lossy().replace('\\', "/"))
                .collect();
            return self
                .estimate_from_tracks(estimate, remote_id, Some(paths))
                .await;
        }

        self.estimate_from_tracks(estimate, remote_id, None).await
    }

    /// Measure a work from its track listing, optionally restricted to paths.
    async fn estimate_from_tracks(
        &self,
        estimate: WorkEstimate,
        remote_id: i64,
        only: Option<std::collections::HashSet<String>>,
    ) -> Result<WorkEstimate> {
        let raw_tracks = self.api.tracks(remote_id).await?;
        let tracks = flatten_tracks(&raw_tracks, &self.filters);
        let selected = select_downloadable(&tracks)?;
        let files: Vec<TrackFile> = selected
            .into_iter()
            .filter(|file| file.order >= 1)
            .filter(|file| match &only {
                Some(paths) => paths.contains(&file.relative.to_string_lossy().replace('\\', "/")),
                None => true,
            })
            .collect();
        self.finish_estimate(estimate, files).await
    }

    /// Fill in sizes and the budget verdict for a set of files to download.
    async fn finish_estimate(
        &self,
        mut estimate: WorkEstimate,
        files: Vec<TrackFile>,
    ) -> Result<WorkEstimate> {
        estimate.files = files.len();
        estimate.bytes = files
            .iter()
            .filter_map(|file| file.size)
            .map(|size| size.max(0) as u64)
            .fold(0u64, u64::saturating_add);
        estimate.size_unknown = files.iter().any(|file| file.size.is_none());

        let local_id = estimate.local_id.unwrap_or_default();
        if let Some(reason) = self.budget_exceeded(local_id, estimate.bytes).await? {
            estimate.skip_reason = Some(reason);
        }
        Ok(estimate)
    }

    /// List the files still missing from a partially downloaded work.
    ///
    /// Returns `None` when no recovery records exist, which means the work's
    /// file list is unknown and cannot be resumed (as opposed to `Some(vec![])`
    /// meaning every recorded file is already present).
    async fn missing_files(&self, local_id: i64) -> Result<Option<Vec<TrackFile>>> {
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
                    size: record.size,
                });
            }
        }
        Ok(Some(missing))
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

        let required = selected
            .iter()
            .filter(|file| file.order >= 1)
            .filter_map(|file| file.size)
            .map(|size| size.max(0) as u64)
            .fold(0u64, u64::saturating_add);
        if let Some(reason) = self.budget_exceeded(local_id, required).await? {
            report.skipped_reason = Some(reason);
            return Ok(report);
        }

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
        self.record_size(local_id, &work_dir).await?;
        Ok(report)
    }

    /// Measure works whose recorded size is still unknown.
    ///
    /// Works downloaded before schema v2 carry `total_size = 0`, which makes
    /// the budget believe the library is smaller than it really is. Measuring
    /// them once per process from the disk keeps the budget honest without
    /// touching the network. Runs at most once per `Downloader` instance and
    /// only when a budget is configured.
    pub async fn backfill_unknown_sizes(&self) -> Result<()> {
        if self.options.max_storage_bytes == 0 {
            return Ok(());
        }
        if self.sizes_backfilled.swap(true, Ordering::Relaxed) {
            return Ok(());
        }
        backfill_work_sizes(&self.files, &self.db).await.map(|_| ())
    }

    /// Reject a download that would push the library past its budget.
    ///
    /// The check compares the recorded library total (plus this work's
    /// server-reported size) against `max_storage_bytes`. A work already
    /// counted in the library is excluded so re-downloading does not double
    /// count. `0` disables the check entirely.
    async fn budget_exceeded(&self, local_id: i64, required: u64) -> Result<Option<String>> {
        if self.options.max_storage_bytes == 0 || required == 0 {
            return Ok(None);
        }
        self.backfill_unknown_sizes().await?;
        let (used, existing) = {
            let db = self.db.lock().await;
            let used = db.total_known_size()?.max(0) as u64;
            let existing = db
                .get_work(local_id)?
                .map(|work| work.total_size.max(0) as u64)
                .unwrap_or(0);
            (used, existing)
        };
        let projected = used.saturating_sub(existing).saturating_add(required);
        if projected <= self.options.max_storage_bytes {
            return Ok(None);
        }
        Ok(Some(format!(
            "storage budget exceeded: needs {} more, budget is {} (used {})",
            format_bytes(required),
            format_bytes(self.options.max_storage_bytes),
            format_bytes(used)
        )))
    }

    /// Recompute and persist the work directory's size after a download.
    async fn record_size(&self, local_id: i64, work_dir: &std::path::Path) -> Result<()> {
        let size = self.files.directory_size(work_dir)?;
        let mut db = self.db.lock().await;
        db.set_total_size(local_id, size as i64)?;
        Ok(())
    }

    /// Backfill file sizes for recovery records that were saved before sizes
    /// were persisted.
    ///
    /// Fetches the track listing once, writes the sizes into both the passed
    /// files and the database, so later estimates can run without any request.
    async fn fill_recovery_sizes(
        &self,
        remote_id: i64,
        local_id: i64,
        files: &mut [TrackFile],
    ) -> Result<()> {
        let raw_tracks = self.api.tracks(remote_id).await?;
        let tracks = flatten_tracks(&raw_tracks, &self.filters);
        let mut sizes = std::collections::HashMap::new();
        for file in &tracks {
            let key = file.relative.to_string_lossy().replace('\\', "/");
            sizes.insert(key, file.size);
        }
        for file in files.iter_mut() {
            if file.size.is_none() {
                let key = file.relative.to_string_lossy().replace('\\', "/");
                file.size = sizes.get(&key).copied().flatten();
            }
        }
        let records = {
            let db = self.db.lock().await;
            db.load_recovery(local_id)?
        };
        if let Some(mut records) = records {
            for record in records.iter_mut() {
                if record.size.is_none() {
                    record.size = sizes.get(&record.path).copied().flatten();
                }
            }
            let mut db = self.db.lock().await;
            db.save_recovery(local_id, records)?;
        }
        Ok(())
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
        let work_dir = self
            .files
            .work_path(local_id, crate::storage::files::Location::Download)?;
        let Some(mut missing) = self.missing_files(local_id).await? else {
            return Ok(None);
        };
        if missing.is_empty() {
            return Ok(None);
        }
        if missing.iter().any(|file| file.size.is_none()) {
            self.fill_recovery_sizes(remote_id, local_id, &mut missing)
                .await?;
        }
        let required = missing
            .iter()
            .filter_map(|file| file.size)
            .map(|size| size.max(0) as u64)
            .fold(0u64, u64::saturating_add);
        if let Some(reason) = self.budget_exceeded(local_id, required).await? {
            return Ok(Some(DownloadReport {
                remote_id,
                local_id: Some(local_id),
                skipped_reason: Some(reason),
                ..DownloadReport::default()
            }));
        }
        let mut report = DownloadReport {
            remote_id,
            local_id: Some(local_id),
            ..DownloadReport::default()
        };
        self.download_files(&missing, &work_dir, &mut report).await;
        self.record_size(local_id, &work_dir).await?;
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

/// Measure every work whose recorded size is still unknown and persist it.
///
/// Works downloaded before schema v2 carry `total_size = 0`, so the library
/// total understates real disk usage and the budget lets oversized batches
/// through. Measuring from disk needs no network and only touches rows that
/// were never filled in. Returns the number of works updated.
pub async fn backfill_work_sizes(
    files: &FileManager,
    db: &Arc<tokio::sync::Mutex<Database>>,
) -> Result<usize> {
    let ids = {
        let db = db.lock().await;
        db.works_with_unknown_size()?
    };
    let mut updated = 0usize;
    for local_id in ids {
        let Some(location) = files.locate(local_id, crate::storage::files::Location::Download)?
        else {
            continue;
        };
        let dir = files.work_path(local_id, location)?;
        let size = files.directory_size(&dir)?;
        if size == 0 {
            continue;
        }
        let mut db = db.lock().await;
        db.set_total_size(local_id, size as i64)?;
        updated += 1;
    }
    Ok(updated)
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
