use std::path::{Path, PathBuf};

use crate::domain::filename::is_media_file;
use crate::domain::id::{id_to_source_name, source_to_id};
use crate::storage::error::{Result, StorageError};

/// Which directory an operation should look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    Download,
    Storage,
}

impl Location {
    pub fn as_str(self) -> &'static str {
        match self {
            Location::Download => "download",
            Location::Storage => "storage",
        }
    }
}

/// Where a work currently lives on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Exists {
    pub download: bool,
    pub storage: bool,
}

impl Exists {
    pub fn any(self) -> bool {
        self.download || self.storage
    }

    /// A human-readable summary such as `download + storage`.
    pub fn describe(self) -> String {
        match (self.download, self.storage) {
            (true, true) => "download + storage".to_string(),
            (true, false) => "download".to_string(),
            (false, true) => "storage".to_string(),
            (false, false) => "absent".to_string(),
        }
    }
}

/// The work directories configured by the user, expanded to absolute paths.
#[derive(Debug, Clone)]
pub struct FileManager {
    download: PathBuf,
    storage: PathBuf,
    view: Option<PathBuf>,
}

impl FileManager {
    pub fn new(download: PathBuf, storage: PathBuf, view: Option<PathBuf>) -> Self {
        Self {
            download,
            storage,
            view,
        }
    }

    /// Create the download, storage, and view directories if missing.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            Some(&self.download),
            Some(&self.storage),
            self.view.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            std::fs::create_dir_all(dir).map_err(|source| StorageError::Io {
                path: dir.display().to_string(),
                source,
            })?;
        }
        Ok(())
    }

    pub fn download_dir(&self) -> &Path {
        &self.download
    }

    pub fn storage_dir(&self) -> &Path {
        &self.storage
    }

    pub fn view_dir(&self) -> Option<&Path> {
        self.view.as_deref()
    }

    /// The directory name for a work (`RJ123456`).
    pub fn work_name(&self, local_id: i64) -> Result<String> {
        id_to_source_name(local_id).map_err(StorageError::from)
    }

    pub fn work_path(&self, local_id: i64, location: Location) -> Result<PathBuf> {
        let name = self.work_name(local_id)?;
        Ok(match location {
            Location::Download => self.download.join(name),
            Location::Storage => self.storage.join(name),
        })
    }

    pub fn exists(&self, local_id: i64) -> Result<Exists> {
        let name = self.work_name(local_id)?;
        Ok(Exists {
            download: self.download.join(&name).is_dir(),
            storage: self.storage.join(&name).is_dir(),
        })
    }

    /// The preferred location for reading a work, defaulting to storage.
    pub fn locate(&self, local_id: i64, prefer: Location) -> Result<Option<Location>> {
        let exists = self.exists(local_id)?;
        Ok(match (exists.storage, exists.download) {
            (true, true) => Some(prefer),
            (true, false) => Some(Location::Storage),
            (false, true) => Some(Location::Download),
            (false, false) => None,
        })
    }

    /// Resolve a work directory, or a file inside it, when it exists.
    pub fn resolve(
        &self,
        local_id: i64,
        relative: &str,
        prefer: Location,
    ) -> Result<Option<PathBuf>> {
        let Some(location) = self.locate(local_id, prefer)? else {
            return Ok(None);
        };
        let base = self.work_path(local_id, location)?;
        let path = if relative.is_empty() {
            base
        } else {
            base.join(relative)
        };
        Ok(path.exists().then_some(path))
    }

    /// Move a downloaded work into storage, optionally replacing existing files.
    ///
    /// Returns the number of files moved; `0` means the download directory had
    /// no such work. Files are moved individually so a partial failure leaves
    /// the remaining download intact for a retry.
    pub fn store(&self, local_id: i64, replace: bool) -> Result<usize> {
        let name = self.work_name(local_id)?;
        let source = self.download.join(&name);
        if !source.is_dir() {
            return Ok(0);
        }
        let destination = self.storage.join(&name);
        let mut moved = 0usize;
        let mut pending = vec![source.clone()];
        while let Some(dir) = pending.pop() {
            let entries = std::fs::read_dir(&dir).map_err(|err| StorageError::Io {
                path: dir.display().to_string(),
                source: err,
            })?;
            for entry in entries {
                let entry = entry.map_err(|err| StorageError::Io {
                    path: dir.display().to_string(),
                    source: err,
                })?;
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let relative = path.strip_prefix(&source).map_err(|_| {
                    StorageError::Config(format!(
                        "path `{}` escaped the work directory",
                        path.display()
                    ))
                })?;
                let target = destination.join(relative);
                if target.exists() {
                    if !replace {
                        continue;
                    }
                    std::fs::remove_file(&target).map_err(|err| StorageError::Io {
                        path: target.display().to_string(),
                        source: err,
                    })?;
                }
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| StorageError::Io {
                        path: parent.display().to_string(),
                        source: err,
                    })?;
                }
                move_file(&path, &target)?;
                moved += 1;
            }
        }
        std::fs::remove_dir_all(&source).map_err(|err| StorageError::Io {
            path: source.display().to_string(),
            source: err,
        })?;
        Ok(moved)
    }

    /// Delete a work's directory from one location.
    ///
    /// Returns `false` when the directory was already absent, so callers can
    /// distinguish "deleted" from "nothing to do" without an error.
    pub fn remove_work(&self, local_id: i64, location: Location) -> Result<bool> {
        let path = self.work_path(local_id, location)?;
        if !path.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&path).map_err(|err| StorageError::Io {
            path: path.display().to_string(),
            source: err,
        })?;
        if location == Location::Storage
            && let Some(view) = self.view_dir()
        {
            let name = self.work_name(local_id)?;
            let link = view.join(&name);
            if link.exists() {
                let _ = std::fs::remove_file(&link);
            }
        }
        Ok(true)
    }

    /// List every work id present in a directory, skipping non-work entries.
    pub fn list(&self, location: Location) -> Result<Vec<i64>> {
        let dir = match location {
            Location::Download => &self.download,
            Location::Storage => &self.storage,
        };
        let mut ids = Vec::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(ids),
            Err(err) => {
                return Err(StorageError::Io {
                    path: dir.display().to_string(),
                    source: err,
                });
            }
        };
        for entry in entries {
            let entry = entry.map_err(|err| StorageError::Io {
                path: dir.display().to_string(),
                source: err,
            })?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let stem = name.split('.').next().unwrap_or("");
            if let Some(id) = source_to_id(stem) {
                ids.push(id);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }

    /// Create the configured view directory when present.
    pub fn ensure_view(&self) -> Result<Option<PathBuf>> {
        let Some(view) = &self.view else {
            return Ok(None);
        };
        std::fs::create_dir_all(view).map_err(|err| StorageError::Io {
            path: view.display().to_string(),
            source: err,
        })?;
        Ok(Some(view.clone()))
    }

    /// Populate the view directory with one symlink per stored work.
    ///
    /// Returns the number of links created or refreshed. Unrelated entries are
    /// left untouched so a user's own files are never deleted.
    pub fn refresh_view(&self) -> Result<Option<usize>> {
        let Some(view) = &self.view else {
            return Ok(None);
        };
        std::fs::create_dir_all(view).map_err(|err| StorageError::Io {
            path: view.display().to_string(),
            source: err,
        })?;
        let mut linked = 0usize;
        for local_id in self.list(Location::Storage)? {
            let name = self.work_name(local_id)?;
            let target = self.storage.join(&name);
            let link = view.join(&name);
            if link.symlink_metadata().is_ok() {
                if link.is_dir()
                    && !link
                        .symlink_metadata()
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false)
                {
                    continue;
                }
                std::fs::remove_file(&link).ok();
            }
            create_symlink(&target, &link)?;
            linked += 1;
        }
        Ok(Some(linked))
    }

    /// Remove one work's link from the view directory.
    pub fn remove_view_link(&self, local_id: i64) -> Result<bool> {
        let Some(view) = &self.view else {
            return Ok(false);
        };
        let name = self.work_name(local_id)?;
        let link = view.join(name);
        let Ok(meta) = link.symlink_metadata() else {
            return Ok(false);
        };
        if !meta.file_type().is_symlink() {
            return Ok(false);
        }
        std::fs::remove_file(&link).map_err(|err| StorageError::Io {
            path: link.display().to_string(),
            source: err,
        })?;
        Ok(true)
    }

    /// Collect playable media files under a work directory, in name order.
    pub fn media_files(&self, dir: &Path) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(current) = pending.pop() {
            let entries = std::fs::read_dir(&current).map_err(|err| StorageError::Io {
                path: current.display().to_string(),
                source: err,
            })?;
            for entry in entries {
                let entry = entry.map_err(|err| StorageError::Io {
                    path: current.display().to_string(),
                    source: err,
                })?;
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if is_media_file(&path) {
                    files.push(path);
                }
            }
        }
        files.sort();
        Ok(files)
    }

    /// Sum the byte size of every regular file under `dir`, recursively.
    ///
    /// Missing directories report `0` so a not-yet-downloaded work never
    /// errors while its size is being recorded.
    pub fn directory_size(&self, dir: &Path) -> Result<u64> {
        let mut total = 0u64;
        let mut pending = vec![dir.to_path_buf()];
        while let Some(current) = pending.pop() {
            let entries = match std::fs::read_dir(&current) {
                Ok(entries) => entries,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => {
                    return Err(StorageError::Io {
                        path: current.display().to_string(),
                        source: err,
                    });
                }
            };
            for entry in entries {
                let entry = entry.map_err(|err| StorageError::Io {
                    path: current.display().to_string(),
                    source: err,
                })?;
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if let Ok(meta) = entry.metadata() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
        Ok(total)
    }
}

/// Format a byte count as a short human-readable string (`1.5 GiB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(unix)]
fn create_symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|err| StorageError::Io {
        path: link.display().to_string(),
        source: err,
    })
}

#[cfg(not(unix))]
fn create_symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::windows::fs::symlink_dir(target, link).map_err(|err| StorageError::Io {
        path: link.display().to_string(),
        source: err,
    })
}

/// Move a file, falling back to copy+delete when a rename crosses devices.
fn move_file(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(from, to).map_err(|err| StorageError::Io {
                path: to.display().to_string(),
                source: err,
            })?;
            std::fs::remove_file(from).map_err(|err| StorageError::Io {
                path: from.display().to_string(),
                source: err,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager(root: &Path) -> FileManager {
        FileManager::new(
            root.join("download"),
            root.join("storage"),
            Some(root.join("view")),
        )
    }

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("asmrone-files-{tag}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(root.join("download")).expect("mkdir");
        std::fs::create_dir_all(root.join("storage")).expect("mkdir");
        root
    }

    #[test]
    fn work_paths_use_source_names() {
        let root = temp_root("paths");
        let fm = manager(&root);
        assert_eq!(fm.work_name(123_456).expect("name"), "RJ123456");
        assert_eq!(
            fm.work_path(123_456, Location::Download).expect("path"),
            root.join("download").join("RJ123456")
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn stores_files_and_removes_download() {
        let root = temp_root("store");
        let fm = manager(&root);
        let source = fm.download_dir().join("RJ200001").join("disc");
        std::fs::create_dir_all(&source).expect("mkdir");
        std::fs::write(source.join("01.mp3"), b"audio").expect("write");
        std::fs::write(source.join("cover.jpg"), b"img").expect("write");

        let moved = fm.store(200_001, true).expect("store");
        assert_eq!(moved, 2);
        assert!(fm.storage_dir().join("RJ200001/disc/01.mp3").is_file());
        assert!(!fm.download_dir().join("RJ200001").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn store_skips_missing_work() {
        let root = temp_root("missing");
        let fm = manager(&root);
        assert_eq!(fm.store(200_002, true).expect("store"), 0);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn store_respects_replace_flag() {
        let root = temp_root("replace");
        let fm = manager(&root);
        let source = fm.download_dir().join("RJ200003");
        std::fs::create_dir_all(&source).expect("mkdir");
        std::fs::write(source.join("a.mp3"), b"new").expect("write");
        let target = fm.storage_dir().join("RJ200003");
        std::fs::create_dir_all(&target).expect("mkdir");
        std::fs::write(target.join("a.mp3"), b"old").expect("write");

        fm.store(200_003, false).expect("store");
        assert_eq!(
            std::fs::read_to_string(target.join("a.mp3")).expect("read"),
            "old"
        );

        let source = fm.download_dir().join("RJ200003");
        std::fs::create_dir_all(&source).expect("mkdir");
        std::fs::write(source.join("a.mp3"), b"new").expect("write");
        fm.store(200_003, true).expect("store");
        assert_eq!(
            std::fs::read_to_string(target.join("a.mp3")).expect("read"),
            "new"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn locate_prefers_existing_copy() {
        let root = temp_root("locate");
        let fm = manager(&root);
        std::fs::create_dir_all(fm.download_dir().join("RJ200004")).expect("mkdir");
        assert_eq!(
            fm.locate(200_004, Location::Storage).expect("locate"),
            Some(Location::Download)
        );
        assert_eq!(fm.exists(200_005).expect("exists"), Exists::default());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn lists_only_valid_work_directories() {
        let root = temp_root("list");
        let fm = manager(&root);
        std::fs::create_dir_all(fm.storage_dir().join("RJ200006")).expect("mkdir");
        std::fs::create_dir_all(fm.storage_dir().join("notawork")).expect("mkdir");
        let ids = fm.list(Location::Storage).expect("list");
        assert_eq!(ids, vec![200_006]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn view_links_stored_works() {
        let root = temp_root("view");
        let fm = manager(&root);
        std::fs::create_dir_all(fm.storage_dir().join("RJ200007")).expect("mkdir");
        std::fs::create_dir_all(fm.storage_dir().join("RJ200008")).expect("mkdir");
        let linked = fm.refresh_view().expect("view").expect("configured");
        assert_eq!(linked, 2);
        let link = root.join("view").join("RJ200007");
        assert!(
            link.symlink_metadata()
                .expect("link")
                .file_type()
                .is_symlink()
        );
        assert!(fm.remove_view_link(200_007).expect("remove"));
        assert!(!fm.remove_view_link(200_007).expect("remove again"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn remove_work_deletes_directory_and_reports_absence() {
        let root = temp_root("removework");
        let fm = manager(&root);
        let dir = fm.storage_dir().join("RJ200010");
        std::fs::create_dir_all(dir.join("disc")).expect("mkdir");
        std::fs::write(dir.join("disc/01.mp3"), b"audio").expect("write");

        assert!(fm.remove_work(200_010, Location::Storage).expect("remove"));
        assert!(!dir.exists());
        assert!(
            !fm.remove_work(200_010, Location::Storage)
                .expect("remove again")
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn remove_work_clears_the_view_link() {
        let root = temp_root("removeview");
        let fm = manager(&root);
        std::fs::create_dir_all(fm.storage_dir().join("RJ200011")).expect("mkdir");
        fm.refresh_view().expect("view");
        let link = root.join("view").join("RJ200011");
        assert!(link.exists());

        fm.remove_work(200_011, Location::Storage).expect("remove");
        assert!(!link.exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn view_is_optional() {
        let root = temp_root("noview");
        let fm = FileManager::new(root.join("download"), root.join("storage"), None);
        assert_eq!(fm.refresh_view().expect("view"), None);
        assert!(!fm.remove_view_link(200_009).expect("remove"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn media_files_are_sorted_and_filtered() {
        let root = temp_root("media");
        let fm = manager(&root);
        let dir = root.join("media");
        std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
        std::fs::write(dir.join("b.mp3"), b"").expect("write");
        std::fs::write(dir.join("a.flac"), b"").expect("write");
        std::fs::write(dir.join("cover.jpg"), b"").expect("write");
        std::fs::write(dir.join("sub/c.wav"), b"").expect("write");
        let files = fm.media_files(&dir).expect("media");
        assert_eq!(files.len(), 3);
        assert!(files.iter().all(|f| !f.ends_with("cover.jpg")));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn directory_size_sums_files_recursively() {
        let root = temp_root("size");
        let fm = manager(&root);
        let dir = root.join("work");
        std::fs::create_dir_all(dir.join("disc2")).expect("mkdir");
        std::fs::write(dir.join("a.mp3"), vec![0u8; 10]).expect("write");
        std::fs::write(dir.join("disc2/b.mp3"), vec![0u8; 25]).expect("write");
        assert_eq!(fm.directory_size(&dir).expect("size"), 35);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn directory_size_of_missing_dir_is_zero() {
        let root = temp_root("size-missing");
        let fm = manager(&root);
        assert_eq!(fm.directory_size(&root.join("absent")).expect("size"), 0);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn formats_bytes_for_humans() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1024 * 1024 * 3 / 2), "1.5 MiB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.0 GiB");
    }
}
