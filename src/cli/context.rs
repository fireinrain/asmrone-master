use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::domain::filter::FilenameFilter;
use crate::service::api::ApiClient;
use crate::service::sync::SyncService;
use crate::storage::config::Config;
use crate::storage::db::Database;
use crate::storage::files::FileManager;
use crate::storage::paths::AppPaths;

/// Everything a command needs, assembled once at startup.
pub struct AppContext {
    pub config: Config,
    pub paths: AppPaths,
    pub files: FileManager,
    pub db: Arc<tokio::sync::Mutex<Database>>,
    pub api: Arc<ApiClient>,
    pub filters: Vec<FilenameFilter>,
    /// Render listings as terminal-width aware tables instead of fixed columns.
    pub pretty: bool,
}

impl AppContext {
    /// Load configuration and open the database.
    ///
    /// A missing `config.toml` is generated from defaults and used straight
    /// away, so the first command a user runs already works.
    pub async fn load(pretty: bool) -> Result<Self> {
        let paths = AppPaths::discover().context("cannot locate the application directory")?;
        paths
            .ensure_all()
            .context("cannot create the application directory")?;
        let config = Config::load_or_init(&paths)?;
        let expanded = config.expanded_paths();
        let files = FileManager::new(expanded.download, expanded.storage, expanded.view);
        files
            .ensure_dirs()
            .context("cannot create download and storage directories")?;
        let db = Database::open(&paths.database_file())?;
        let api = Arc::new(ApiClient::from_config(
            &config.api_base(),
            &config.username,
            &config.password,
            config.proxy.as_ref().map(|proxy| proxy.as_str()),
            config.api_max_concurrent_requests,
            config.api_max_requests_per_second as f64,
            paths.cache_dir(),
        )?);
        let filters = config.compiled_filters()?;
        Ok(Self {
            config,
            paths,
            files,
            db: Arc::new(tokio::sync::Mutex::new(db)),
            api,
            filters,
            pretty,
        })
    }

    /// A sync service sharing this context's API client and database.
    pub fn sync_service(&self) -> SyncService {
        SyncService::new(self.api.clone(), self.db.clone())
    }

    /// Resolve a user-supplied id (local or remote) into a local id.
    pub async fn resolve_local(&self, id: i64) -> Result<i64> {
        if crate::domain::id::is_local_source_id(id) {
            return Ok(id);
        }
        let db = self.db.lock().await;
        let name = crate::cli::label(id);
        db.local_id_for_remote(id)?.with_context(|| {
            format!("work {name} is not stored locally; run `asmrone-master dl {name}` first")
        })
    }

    /// The directory holding a stored work's files.
    pub fn work_dir(&self, local_id: i64) -> Result<PathBuf> {
        self.files
            .locate(local_id, crate::storage::files::Location::Storage)?
            .map(|location| self.files.work_path(local_id, location))
            .transpose()?
            .with_context(|| format!("work {} is not stored on disk", crate::cli::label(local_id)))
    }
}
