use std::path::{Path, PathBuf};

use crate::storage::error::{Result, StorageError};

/// Environment variable that overrides the application root for tests and
/// portable installs. When set, every directory lives under this root.
pub const HOME_ENV: &str = "ASMRONE_HOME";

/// Directory name created under the user's home.
pub const ROOT_DIR: &str = ".asmrone-master";

/// A single application root with purpose-specific subdirectories.
///
/// Everything the client writes lives under one directory so users can find,
/// back up, or delete their data in one place:
///
/// ```text
/// ~/.asmrone-master/
///   config.toml   settings
///   data/         SQLite database
///   download/     default download target
///   storage/      default library target
///   cache/        stream buffers and login tokens
///   log/          tracing output
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    root: PathBuf,
}

impl AppPaths {
    /// Discover the application root from the environment or the user's home.
    pub fn discover() -> Result<Self> {
        if let Some(root) = std::env::var_os(HOME_ENV) {
            return Ok(Self::under(&PathBuf::from(root)));
        }
        let home = dirs::home_dir().ok_or(StorageError::NoHomeDirectory)?;
        Ok(Self::under(&home.join(ROOT_DIR)))
    }

    /// Layout rooted at an explicit directory, used by tests and `HOME_ENV`.
    pub fn under(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn download_dir(&self) -> PathBuf {
        self.root.join("download")
    }

    pub fn storage_dir(&self) -> PathBuf {
        self.root.join("storage")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn log_dir(&self) -> PathBuf {
        self.root.join("log")
    }

    pub fn database_file(&self) -> PathBuf {
        self.data_dir().join("asmrone.db")
    }

    /// Create the root and every subdirectory if missing.
    ///
    /// Directories are restricted to the owner on Unix: they hold download
    /// history, the library index and the login cache, none of which should be
    /// readable by other accounts on the machine.
    pub fn ensure_all(&self) -> Result<()> {
        for dir in [
            self.root.clone(),
            self.data_dir(),
            self.download_dir(),
            self.storage_dir(),
            self.cache_dir(),
            self.log_dir(),
        ] {
            std::fs::create_dir_all(&dir).map_err(|source| StorageError::Io {
                path: dir.display().to_string(),
                source,
            })?;
            restrict_dir_to_owner(&dir)?;
        }
        Ok(())
    }
}

/// Give a directory owner-only permissions on Unix.
///
/// Only the permission bits are narrowed, never widened, so an explicitly
/// shared download directory keeps whatever access its owner granted it.
fn restrict_dir_to_owner(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(dir).map_err(|source| StorageError::Io {
            path: dir.display().to_string(),
            source,
        })?;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode & 0o700)).map_err(
                |source| StorageError::Io {
                    path: dir.display().to_string(),
                    source,
                },
            )?;
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_subdirectories() {
        let paths = AppPaths::under(Path::new("/tmp/asmrone"));
        assert_eq!(
            paths.config_file(),
            PathBuf::from("/tmp/asmrone/config.toml")
        );
        assert_eq!(
            paths.database_file(),
            PathBuf::from("/tmp/asmrone/data/asmrone.db")
        );
        assert_eq!(paths.download_dir(), PathBuf::from("/tmp/asmrone/download"));
        assert_eq!(paths.storage_dir(), PathBuf::from("/tmp/asmrone/storage"));
    }

    #[test]
    fn ensure_creates_every_directory() {
        let root = std::env::temp_dir().join(format!("asmrone-paths-{}", std::process::id()));
        let paths = AppPaths::under(&root);
        paths.ensure_all().expect("directories created");
        assert!(paths.config_file().parent().expect("parent").is_dir());
        assert!(paths.data_dir().is_dir());
        assert!(paths.download_dir().is_dir());
        assert!(paths.storage_dir().is_dir());
        assert!(paths.cache_dir().is_dir());
        assert!(paths.log_dir().is_dir());
        std::fs::remove_dir_all(&root).ok();
    }
}
