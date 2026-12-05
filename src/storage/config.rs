use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::domain::filter::{FilenameFilter, FilterKind, FilterRange};
use crate::storage::error::{Result, StorageError};
use crate::storage::paths::AppPaths;

/// Default API host used when the user leaves `api_channel` empty.
pub const DEFAULT_API_CHANNEL: &str = "api.asmr.one";
pub const DEFAULT_USERNAME: &str = "guest";
pub const DEFAULT_PASSWORD: &str = "guest";

/// Comment block prepended to a freshly generated `config.toml`.
const TEMPLATE_HEADER: &str = r#"# asmr.one client configuration.
# Every file lives under the application root (default ~/.asmrone-master/).
# Change values here or use `asmrone config --help` for guided edits.
"#;

/// Proxy protocols the client can route traffic through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyScheme {
    Http,
    Https,
    #[default]
    Socks5,
}

impl ProxyScheme {
    /// The URL scheme as accepted by reqwest.
    pub fn as_str(self) -> &'static str {
        match self {
            ProxyScheme::Http => "http",
            ProxyScheme::Https => "https",
            ProxyScheme::Socks5 => "socks5",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "http" => Some(ProxyScheme::Http),
            "https" => Some(ProxyScheme::Https),
            "socks5" | "socks5h" | "socks" => Some(ProxyScheme::Socks5),
            _ => None,
        }
    }
}

/// Network proxy settings, either disabled or pointed at a single server.
///
/// Accepts a bare `host:port` in the shorthand form and fills in the scheme,
/// so `--proxy 127.0.0.1:7890` works without extra typing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ProxyUrl(String);

impl<'de> Deserialize<'de> for ProxyUrl {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        ProxyUrl::parse(&raw).map_err(serde::de::Error::custom)
    }
}

impl ProxyUrl {
    /// Normalize user input into a full proxy URL.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(StorageError::Config("proxy URL must not be empty".into()));
        }
        if let Some((scheme, rest)) = trimmed.split_once("://") {
            let scheme = ProxyScheme::parse(scheme).ok_or_else(|| {
                StorageError::Config(format!(
                    "unsupported proxy scheme `{scheme}`; use http, https, or socks5"
                ))
            })?;
            if rest.is_empty() || !rest.contains(':') {
                return Err(StorageError::Config(format!(
                    "proxy `{trimmed}` is missing a host and port"
                )));
            }
            return Ok(Self(format!("{}://{rest}", scheme.as_str())));
        }
        if !trimmed.contains(':') {
            return Err(StorageError::Config(format!(
                "proxy `{trimmed}` is missing a port; expected host:port"
            )));
        }
        Ok(Self(format!("http://{trimmed}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn scheme(&self) -> Option<ProxyScheme> {
        self.0
            .split_once("://")
            .and_then(|(s, _)| ProxyScheme::parse(s))
    }
}

impl std::fmt::Display for ProxyUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for ProxyUrl {
    fn from(raw: String) -> Self {
        Self(raw)
    }
}

impl From<ProxyUrl> for String {
    fn from(value: ProxyUrl) -> Self {
        value.0
    }
}

/// One `[[filename_filters]]` entry as written in `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilenameFilterConfig {
    #[serde(default)]
    pub regex: String,
    #[serde(default, rename = "type")]
    pub kind: FilterKindConfig,
    #[serde(default)]
    pub range: FilterRangeConfig,
    #[serde(default, rename = "excat_match")]
    pub exact_match: bool,
    #[serde(default = "default_true")]
    pub ignore_case: bool,
    #[serde(default)]
    pub disable_when_nothing_to_download: bool,
    #[serde(default = "default_order")]
    pub disable_order: u32,
}

fn default_true() -> bool {
    true
}

fn default_order() -> u32 {
    1
}

/// Serialized form of [`FilterKind`]; defaults to `exclude` like the Python client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterKindConfig {
    Include,
    #[default]
    Exclude,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterRangeConfig {
    File,
    Directory,
    #[default]
    All,
}

impl FilenameFilterConfig {
    /// Compile the raw config into a domain filter.
    pub fn compile(&self) -> Result<FilenameFilter> {
        let kind = match self.kind {
            FilterKindConfig::Include => FilterKind::Include,
            FilterKindConfig::Exclude => FilterKind::Exclude,
        };
        let range = match self.range {
            FilterRangeConfig::File => FilterRange::File,
            FilterRangeConfig::Directory => FilterRange::Directory,
            FilterRangeConfig::All => FilterRange::All,
        };
        FilenameFilter::new(
            &self.regex,
            kind,
            range,
            self.ignore_case,
            self.exact_match,
            self.disable_when_nothing_to_download,
            self.disable_order,
        )
        .map_err(|err| {
            StorageError::Config(format!("invalid filename filter `{}`: {err}", self.regex))
        })
    }
}

/// Optional behaviors toggled by `[sync]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncConfig {
    #[serde(default)]
    pub star: bool,
    #[serde(default)]
    pub comment: bool,
    #[serde(default)]
    pub progress: bool,
    #[serde(default)]
    pub playlist: bool,
}

/// The full application configuration, mirroring the Python `Config` dataclass.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_username")]
    pub username: String,
    #[serde(default = "default_password")]
    pub password: String,
    #[serde(default, deserialize_with = "de_optional_proxy")]
    pub proxy: Option<ProxyUrl>,
    #[serde(default)]
    pub api_channel: Option<String>,
    #[serde(default = "default_concurrency")]
    pub api_max_concurrent_requests: u32,
    #[serde(default = "default_rps")]
    pub api_max_requests_per_second: u32,
    pub download_path: PathBuf,
    pub storage_path: PathBuf,
    #[serde(default)]
    pub view_path: Option<PathBuf>,
    #[serde(default = "default_tagger")]
    pub default_tagger: String,
    #[serde(default = "default_tag_strategy")]
    pub tag_strategy: String,
    #[serde(default)]
    pub tag_filter: Vec<String>,
    #[serde(default)]
    pub fetch_cover: bool,
    #[serde(default)]
    pub display_cover: bool,
    #[serde(default)]
    pub filename_filters: Vec<FilenameFilterConfig>,
    #[serde(default)]
    pub playlist_aliases: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub sync: SyncConfig,
}

fn default_username() -> String {
    DEFAULT_USERNAME.to_string()
}

fn default_password() -> String {
    DEFAULT_PASSWORD.to_string()
}

fn default_concurrency() -> u32 {
    3
}

fn default_rps() -> u32 {
    3
}

fn default_tagger() -> String {
    "tag".to_string()
}

fn default_tag_strategy() -> String {
    "common_only".to_string()
}

/// Treat an empty `proxy` value as "no proxy" instead of a parse error.
fn de_optional_proxy<'de, D>(deserializer: D) -> std::result::Result<Option<ProxyUrl>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw {
        Some(value) if !value.trim().is_empty() => ProxyUrl::parse(&value)
            .map(Some)
            .map_err(serde::de::Error::custom),
        _ => Ok(None),
    }
}

/// Quote a path for a TOML basic string.
fn escape_toml_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

impl Config {
    /// Load `config.toml` from `paths`, writing a starter file on first run.
    ///
    /// A freshly written file is loaded and returned immediately, so the very
    /// first invocation already works with sane defaults instead of asking the
    /// user to edit the file and rerun.
    pub fn load_or_init(paths: &AppPaths) -> Result<Self> {
        let file = paths.config_file();
        if !file.exists() {
            let body = Self::render_template(paths);
            std::fs::write(&file, body).map_err(|source| StorageError::Io {
                path: file.display().to_string(),
                source,
            })?;
        }
        Self::load(&file)
    }

    /// Render the starter configuration with explanatory comments.
    ///
    /// The file is written by hand rather than by the serializer so every
    /// option keeps a short doc comment and a working default.
    fn render_template(paths: &AppPaths) -> String {
        let download = escape_toml_path(&paths.download_dir());
        let storage = escape_toml_path(&paths.storage_dir());
        format!(
            r#"{TEMPLATE_HEADER}
username = "{username}"
password = "{password}"

# Route requests through a proxy. Supported schemes: http, https, socks5.
# A bare `host:port` is treated as an HTTP proxy. Set to "" to connect directly.
# Examples:
#   proxy = "http://127.0.0.1:7890"
#   proxy = "https://user:pass@proxy.example:8443"
#   proxy = "socks5://127.0.0.1:1080"
proxy = ""

# API host; defaults to {api} when empty.
api_channel = "{api}"
api_max_concurrent_requests = 3
api_max_requests_per_second = 3

# Where downloaded works are written.
download_path = "{download}"
# Where the managed library is kept.
storage_path = "{storage}"

default_tagger = "tag"
tag_strategy = "common_only"
tag_filter = []
fetch_cover = false
display_cover = false

[playlist_aliases]
liked = "__SYS_PLAYLIST_LIKED"
marked = "__SYS_PLAYLIST_MARKED"

[sync]
star = false
comment = false
progress = false
playlist = false
"#,
            username = DEFAULT_USERNAME,
            password = DEFAULT_PASSWORD,
            api = DEFAULT_API_CHANNEL,
        )
    }

    pub fn load(file: &Path) -> Result<Self> {
        let body = std::fs::read_to_string(file).map_err(|source| StorageError::Io {
            path: file.display().to_string(),
            source,
        })?;
        let config: Config =
            toml::from_str(&body).map_err(|err| StorageError::Config(err.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// A starter configuration, rendered by [`Config::render_template`].
    ///
    /// Kept separate so tests can assert the written file parses back into
    /// exactly these values.
    #[cfg(test)]
    pub fn template(paths: &AppPaths) -> Self {
        let mut aliases = std::collections::BTreeMap::new();
        aliases.insert("liked".to_string(), "__SYS_PLAYLIST_LIKED".to_string());
        aliases.insert("marked".to_string(), "__SYS_PLAYLIST_MARKED".to_string());
        Self {
            username: DEFAULT_USERNAME.to_string(),
            password: DEFAULT_PASSWORD.to_string(),
            proxy: None,
            api_channel: Some(DEFAULT_API_CHANNEL.to_string()),
            api_max_concurrent_requests: 3,
            api_max_requests_per_second: 3,
            download_path: paths.download_dir(),
            storage_path: paths.storage_dir(),
            view_path: None,
            default_tagger: "tag".to_string(),
            tag_strategy: "common_only".to_string(),
            tag_filter: Vec::new(),
            fetch_cover: false,
            display_cover: false,
            filename_filters: Vec::new(),
            playlist_aliases: aliases,
            sync: SyncConfig::default(),
        }
    }

    fn validate(&self) -> Result<()> {
        if self.api_max_concurrent_requests == 0 {
            return Err(StorageError::Config(
                "api_max_concurrent_requests must be positive".into(),
            ));
        }
        if self.default_tagger != "tag" && self.default_tagger != "tagw" {
            return Err(StorageError::Config(format!(
                "default_tagger must be `tag` or `tagw`, got `{}`",
                self.default_tagger
            )));
        }
        Ok(())
    }

    /// The API base URL, normalized to `https://<host>/api/`.
    ///
    /// Routes are appended verbatim (`work/{id}`, `auth/me`), so the base must
    /// end with the `/api/` prefix and a trailing slash.
    pub fn api_base(&self) -> String {
        let host = self
            .api_channel
            .as_deref()
            .map(str::trim)
            .filter(|host| !host.is_empty())
            .unwrap_or(DEFAULT_API_CHANNEL);
        let trimmed = if host.starts_with("http://") || host.starts_with("https://") {
            host.trim_end_matches('/').to_string()
        } else {
            format!("https://{}", host.trim_end_matches('/'))
        };
        if trimmed.ends_with("/api") {
            format!("{trimmed}/")
        } else {
            format!("{trimmed}/api/")
        }
    }

    /// Compiled filename filters, failing fast on invalid regexes.
    pub fn compiled_filters(&self) -> Result<Vec<FilenameFilter>> {
        self.filename_filters
            .iter()
            .map(FilenameFilterConfig::compile)
            .collect()
    }

    /// Expand `~` in configured paths.
    pub fn expanded_paths(&self) -> ExpandedPaths {
        ExpandedPaths {
            download: expand_tilde(&self.download_path),
            storage: expand_tilde(&self.storage_path),
            view: self.view_path.as_deref().map(expand_tilde),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedPaths {
    pub download: PathBuf,
    pub storage: PathBuf,
    pub view: Option<PathBuf>,
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| path.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Config {
        Config {
            username: "guest".into(),
            password: "guest".into(),
            proxy: None,
            api_channel: None,
            api_max_concurrent_requests: 3,
            api_max_requests_per_second: 3,
            download_path: PathBuf::from("~/Downloads/asmr"),
            storage_path: PathBuf::from("~/Music/asmr"),
            view_path: None,
            default_tagger: "tag".into(),
            tag_strategy: "common_only".into(),
            tag_filter: vec!["noisy".into()],
            fetch_cover: false,
            display_cover: false,
            filename_filters: vec![FilenameFilterConfig {
                regex: r".*\.wav$".into(),
                kind: FilterKindConfig::Exclude,
                range: FilterRangeConfig::File,
                exact_match: false,
                ignore_case: true,
                disable_when_nothing_to_download: true,
                disable_order: 1,
            }],
            playlist_aliases: Default::default(),
            sync: SyncConfig::default(),
        }
    }

    #[test]
    fn api_base_appends_the_api_prefix() {
        let mut config = sample();
        assert_eq!(config.api_base(), "https://api.asmr.one/api/");
        config.api_channel = Some("api.asmr-200.com".into());
        assert_eq!(config.api_base(), "https://api.asmr-200.com/api/");
        config.api_channel = Some("http://localhost:8080/".into());
        assert_eq!(config.api_base(), "http://localhost:8080/api/");
        config.api_channel = Some("https://api.asmr.one/api/".into());
        assert_eq!(config.api_base(), "https://api.asmr.one/api/");
        config.api_channel = Some("https://api.asmr.one/api".into());
        assert_eq!(config.api_base(), "https://api.asmr.one/api/");
    }

    #[test]
    fn api_base_builds_requestable_urls() {
        let base = sample().api_base();
        assert_eq!(format!("{base}auth/me"), "https://api.asmr.one/api/auth/me");
        assert_eq!(
            format!("{base}work/1683351"),
            "https://api.asmr.one/api/work/1683351"
        );
    }

    #[test]
    fn compiles_filters() {
        let filters = sample().compiled_filters().expect("valid");
        assert_eq!(filters.len(), 1);
    }

    #[test]
    fn rejects_bad_tagger() {
        let mut config = sample();
        config.default_tagger = "bad".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn round_trips_toml() {
        let config = sample();
        let text = toml::to_string_pretty(&config).expect("serialize");
        let parsed: Config = toml::from_str(&text).expect("deserialize");
        assert_eq!(parsed.tag_filter, config.tag_filter);
        assert_eq!(parsed.filename_filters[0].regex, r".*\.wav$");
    }

    #[test]
    fn accepts_http_https_and_socks5_proxies() {
        for raw in [
            "http://127.0.0.1:7890",
            "https://user:pass@proxy.example:8443",
            "socks5://127.0.0.1:1080",
            "socks5h://127.0.0.1:1080",
        ] {
            assert!(ProxyUrl::parse(raw).is_ok(), "{raw} should parse");
        }
    }

    #[test]
    fn bare_host_port_defaults_to_http() {
        let proxy = ProxyUrl::parse("127.0.0.1:7890").expect("shorthand");
        assert_eq!(proxy.as_str(), "http://127.0.0.1:7890");
        assert_eq!(proxy.scheme(), Some(ProxyScheme::Http));
    }

    #[test]
    fn rejects_unknown_proxy_scheme() {
        assert!(ProxyUrl::parse("ftp://127.0.0.1:21").is_err());
        assert!(ProxyUrl::parse("127.0.0.1").is_err());
    }

    #[test]
    fn proxy_round_trips_through_toml() {
        let mut config = sample();
        config.proxy = Some(ProxyUrl::parse("socks5://127.0.0.1:1080").expect("proxy"));
        let text = toml::to_string_pretty(&config).expect("serialize");
        let parsed: Config = toml::from_str(&text).expect("deserialize");
        assert_eq!(
            parsed.proxy.expect("proxy").as_str(),
            "socks5://127.0.0.1:1080"
        );
    }

    #[test]
    fn load_or_init_returns_usable_config_on_first_run() {
        let root = std::env::temp_dir().join(format!("asmrone-cfg-{}", std::process::id()));
        let paths = AppPaths::under(&root);
        paths.ensure_all().expect("dirs");
        let config = Config::load_or_init(&paths).expect("init");
        assert_eq!(config.username, "guest");
        assert_eq!(config.download_path, paths.download_dir());
        assert!(paths.config_file().exists());
        let reloaded = Config::load_or_init(&paths).expect("load");
        assert_eq!(reloaded.storage_path, paths.storage_dir());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rendered_template_matches_defaults() {
        let root = std::env::temp_dir().join(format!("asmrone-tpl-{}", std::process::id()));
        let paths = AppPaths::under(&root);
        let body = Config::render_template(&paths);
        let parsed: Config = toml::from_str(&body).expect("template parses");
        let expected = Config::template(&paths);
        assert_eq!(parsed.username, expected.username);
        assert_eq!(parsed.download_path, expected.download_path);
        assert_eq!(parsed.storage_path, expected.storage_path);
        assert_eq!(parsed.playlist_aliases, expected.playlist_aliases);
        assert!(parsed.proxy.is_none());
        assert!(body.contains("socks5://127.0.0.1:1080"));
    }
}
