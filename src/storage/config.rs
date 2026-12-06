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
# Change values here or use `asmrone-master config --help` for guided edits.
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
    /// How many files may transfer at once.
    ///
    /// Kept separate from `api_max_concurrent_requests`, which limits JSON API
    /// calls: a library scan should not be slowed down by, nor saturate, the
    /// same budget as file transfers.
    #[serde(default = "default_download_concurrency")]
    pub download_concurrency: u32,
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
    /// Maximum total bytes the library may occupy. `0` means unlimited.
    ///
    /// Accepts a bare byte count (`1073741824`) or a human-readable size
    /// (`"10MB"`, `"1.5GB"`, `"2TB"`, `"unlimited"`).
    #[serde(default, deserialize_with = "de_size_limit")]
    pub max_storage_bytes: u64,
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

fn default_download_concurrency() -> u32 {
    4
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

/// Deserialize `max_storage_bytes` from either an integer or a size string.
///
/// TOML keeps `max_storage_bytes = 1073741824` an integer while
/// `max_storage_bytes = "10GB"` arrives as a string; both are accepted.
fn de_size_limit<'de, D>(deserializer: D) -> std::result::Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bytes(u64),
        Text(String),
    }
    match Raw::deserialize(deserializer)? {
        Raw::Bytes(bytes) => Ok(bytes),
        Raw::Text(text) => parse_size_limit(&text).map_err(serde::de::Error::custom),
    }
}

/// Parse a human-readable storage limit into bytes.
///
/// Accepts a bare byte count (`"1073741824"`), a size with a unit
/// (`"10MB"`, `"1.5GB"`, `"2TB"`, `"512 KiB"`), or `"unlimited"` / `""` /
/// `"0"` to disable the limit. `MB`/`GB`/`TB` are binary (powers of 1024),
/// matching how sizes are displayed elsewhere; `KiB`/`MiB`/`GiB`/`TiB` are
/// accepted as aliases for the same values.
pub fn parse_size_limit(raw: &str) -> std::result::Result<u64, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(0);
    }
    let lower = text.to_ascii_lowercase();
    if matches!(lower.as_str(), "0" | "none" | "unlimited" | "off") {
        return Ok(0);
    }

    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '_'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number = number.trim().replace('_', "");
    if number.is_empty() {
        return Err(format!("size `{raw}` is missing a number"));
    }
    let value: f64 = number
        .parse()
        .map_err(|_| format!("size `{raw}` has an invalid number `{number}`"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("size `{raw}` must be a non-negative number"));
    }

    let unit = unit.trim().to_ascii_lowercase();
    let factor = match unit.as_str() {
        "" | "b" | "byte" | "bytes" => 1u64,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        "t" | "tb" | "tib" => 1024u64.pow(4),
        "p" | "pb" | "pib" => 1024u64.pow(5),
        other => {
            return Err(format!(
                "size `{raw}` has an unknown unit `{other}`; use B, KB, MB, GB, TB, or PB"
            ));
        }
    };
    let bytes = value * factor as f64;
    if bytes > u64::MAX as f64 {
        return Err(format!("size `{raw}` is too large"));
    }
    Ok(bytes as u64)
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
            Self::restrict_to_owner(&file)?;
        }
        Self::load(&file)
    }

    /// Tighten a freshly written file so only its owner can read it.
    ///
    /// `config.toml` holds the account password in plain text, so the default
    /// `0644` from `fs::write` would expose it to every user on the machine.
    /// On Windows the file inherits the directory ACL, so there is nothing to do.
    fn restrict_to_owner(path: &Path) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
                |source| StorageError::Io {
                    path: path.display().to_string(),
                    source,
                },
            )?;
        }
        #[cfg(not(unix))]
        let _ = path;
        Ok(())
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
# How many files may transfer in parallel, independent of the API limits above.
download_concurrency = 4

# Where downloaded works are written.
download_path = "{download}"
# Where the managed library is kept.
storage_path = "{storage}"

default_tagger = "tag"
tag_strategy = "common_only"
tag_filter = []
fetch_cover = false
display_cover = false

# Storage budget for the library, in bytes. 0 disables the limit.
# Downloads that would exceed this budget are refused with a clear warning.
# Accepts a plain byte count or a human-readable size:
#   max_storage_bytes = 0            # unlimited
#   max_storage_bytes = "10MB"
#   max_storage_bytes = "1.5GB"
#   max_storage_bytes = "2TB"
#   max_storage_bytes = 1073741824   # same as 1GB
max_storage_bytes = 0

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
            download_concurrency: 4,
            download_path: paths.download_dir(),
            storage_path: paths.storage_dir(),
            view_path: None,
            default_tagger: "tag".to_string(),
            tag_strategy: "common_only".to_string(),
            tag_filter: Vec::new(),
            fetch_cover: false,
            display_cover: false,
            max_storage_bytes: 0,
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
        if self.api_max_requests_per_second == 0 {
            return Err(StorageError::Config(
                "api_max_requests_per_second must be positive".into(),
            ));
        }
        if self.download_concurrency == 0 {
            return Err(StorageError::Config(
                "download_concurrency must be positive".into(),
            ));
        }
        if self.default_tagger != "tag" && self.default_tagger != "tagw" {
            return Err(StorageError::Config(format!(
                "default_tagger must be `tag` or `tagw`, got `{}`",
                self.default_tagger
            )));
        }
        if crate::storage::db::TagStrategy::parse(&self.tag_strategy).is_none() {
            return Err(StorageError::Config(format!(
                "tag_strategy must be one of `common_only`, `accept_all`, `except_rejected`; got `{}`",
                self.tag_strategy
            )));
        }
        Ok(())
    }

    /// Parsed tag strategy.
    ///
    /// [`Config::validate`] rejects unknown strategies when the file is loaded,
    /// so every `Config` reaching runtime already holds a valid value. Using
    /// `expect` instead of a fallback keeps a typo from silently downgrading
    /// the strategy to `common_only`.
    pub fn tag_strategy(&self) -> crate::storage::db::TagStrategy {
        crate::storage::db::TagStrategy::parse(&self.tag_strategy)
            .expect("tag_strategy is validated when the config is loaded")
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
            download_concurrency: 4,
            download_path: PathBuf::from("~/Downloads/asmr"),
            storage_path: PathBuf::from("~/Music/asmr"),
            view_path: None,
            default_tagger: "tag".into(),
            tag_strategy: "common_only".into(),
            tag_filter: vec!["noisy".into()],
            fetch_cover: false,
            display_cover: false,
            max_storage_bytes: 0,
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
    fn parses_human_readable_size_limits() {
        assert_eq!(parse_size_limit("0").expect("zero"), 0);
        assert_eq!(parse_size_limit("unlimited").expect("unlimited"), 0);
        assert_eq!(parse_size_limit("").expect("empty"), 0);
        assert_eq!(parse_size_limit("1024").expect("bytes"), 1024);
        assert_eq!(parse_size_limit("10MB").expect("mb"), 10 * 1024 * 1024);
        assert_eq!(
            parse_size_limit("1.5GB").expect("gb"),
            3 * 1024 * 1024 * 1024 / 2
        );
        assert_eq!(parse_size_limit("2TB").expect("tb"), 2 * 1024u64.pow(4));
        assert_eq!(parse_size_limit("512 KiB").expect("kib"), 512 * 1024);
        assert_eq!(parse_size_limit("1_000").expect("underscores"), 1000);
    }

    #[test]
    fn rejects_malformed_size_limits() {
        assert!(parse_size_limit("ten").is_err());
        assert!(parse_size_limit("10XB").is_err());
        assert!(parse_size_limit("-5MB").is_err());
    }

    #[test]
    fn config_accepts_size_limits_as_text_or_bytes() {
        let parsed: Config = toml::from_str(
            r#"
username = "guest"
password = "guest"
download_path = "/tmp/d"
storage_path = "/tmp/s"
max_storage_bytes = "10MB"
"#,
        )
        .expect("string limit parses");
        assert_eq!(parsed.max_storage_bytes, 10 * 1024 * 1024);

        let parsed: Config = toml::from_str(
            r#"
username = "guest"
password = "guest"
download_path = "/tmp/d"
storage_path = "/tmp/s"
max_storage_bytes = 0
"#,
        )
        .expect("integer limit parses");
        assert_eq!(parsed.max_storage_bytes, 0);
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
        assert_eq!(parsed.password, expected.password);
        assert_eq!(parsed.proxy, expected.proxy);
        assert_eq!(parsed.api_channel, expected.api_channel);
        assert_eq!(
            parsed.api_max_concurrent_requests,
            expected.api_max_concurrent_requests
        );
        assert_eq!(
            parsed.api_max_requests_per_second,
            expected.api_max_requests_per_second
        );
        assert_eq!(parsed.download_concurrency, expected.download_concurrency);
        assert_eq!(parsed.download_path, expected.download_path);
        assert_eq!(parsed.storage_path, expected.storage_path);
        assert_eq!(parsed.view_path, expected.view_path);
        assert_eq!(parsed.default_tagger, expected.default_tagger);
        assert_eq!(parsed.tag_strategy, expected.tag_strategy);
        assert_eq!(parsed.tag_filter, expected.tag_filter);
        assert_eq!(parsed.fetch_cover, expected.fetch_cover);
        assert_eq!(parsed.display_cover, expected.display_cover);
        assert_eq!(parsed.max_storage_bytes, expected.max_storage_bytes);
        assert_eq!(
            parsed.filename_filters.len(),
            expected.filename_filters.len()
        );
        assert_eq!(parsed.playlist_aliases, expected.playlist_aliases);
        assert_eq!(parsed.sync.star, expected.sync.star);
        assert_eq!(parsed.sync.comment, expected.sync.comment);
        assert_eq!(parsed.sync.progress, expected.sync.progress);
        assert_eq!(parsed.sync.playlist, expected.sync.playlist);

        assert!(body.contains("socks5://127.0.0.1:1080"));
    }

    /// A typo in `tag_strategy` must fail loudly at load time rather than
    /// silently falling back to `common_only` while filtering tags.
    #[test]
    fn rejects_bad_tag_strategy() {
        let mut config = sample();
        config.tag_strategy = "acceptall".into();
        assert!(config.validate().is_err());

        config.tag_strategy = "accept_all".into();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn rejects_zero_concurrency_and_rate_limits() {
        let mut config = sample();

        config.api_max_requests_per_second = 0;
        assert!(config.validate().is_err());
        config.api_max_requests_per_second = 3;

        config.download_concurrency = 0;
        assert!(config.validate().is_err());
        config.download_concurrency = 4;

        assert!(config.validate().is_ok());
    }

    /// The helper used by runtime code must agree with the validated value.
    #[test]
    fn tag_strategy_accessor_matches_parsed_value() {
        let config = sample();
        assert_eq!(
            config.tag_strategy(),
            crate::storage::db::TagStrategy::CommonOnly
        );
    }
}
