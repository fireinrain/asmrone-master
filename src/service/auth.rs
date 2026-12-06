use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::service::error::{Result, ServiceError};

/// The user agent sent on every request, matching the Python client's identity.
pub const USER_AGENT: &str = "asmrone-master (https://github.com/slqy123/ASMRManager)";

/// A cached login token and its associated recommender id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoginCache {
    pub token: String,
    pub recommender_uuid: String,
    pub expire_time: i64,
    pub username: String,
}

/// A read-only view of the current login state, safe to print.
///
/// The token itself is deliberately excluded so callers cannot accidentally
/// log credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub username: String,
    pub logged_in: bool,
    pub expires_at: Option<i64>,
}

/// JWT login state, persisted per (base_url, username) pair.
///
/// Mirrors the Python `LoginAuth`: tokens are cached on disk, reused until
/// they expire, and refreshed automatically when missing or stale.
pub struct Auth {
    username: String,
    password: String,
    cache_path: PathBuf,
    token: Option<String>,
    recommender_uuid: String,
}

impl Auth {
    pub fn new(username: &str, password: &str, base_url: &str, cache_dir: &Path) -> Self {
        let key = cache_key(base_url, username);
        Self {
            username: username.to_string(),
            password: password.to_string(),
            cache_path: cache_dir.join("auth").join(format!("{key}.json")),
            token: None,
            recommender_uuid: String::new(),
        }
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn password(&self) -> &str {
        &self.password
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub fn recommender_uuid(&self) -> &str {
        &self.recommender_uuid
    }

    /// Describe the current login state without exposing the token.
    pub fn session_info(&self) -> SessionInfo {
        SessionInfo {
            username: self.username.clone(),
            logged_in: self.token.is_some(),
            expires_at: self.token.as_deref().and_then(jwt_expiry),
        }
    }

    /// Drop the in-memory token and delete the on-disk cache.
    ///
    /// Returns whether a cache file was actually removed.
    pub fn logout(&mut self) -> bool {
        self.token = None;
        self.recommender_uuid.clear();
        std::fs::remove_file(&self.cache_path).is_ok()
    }

    /// Load a still-valid cache; returns `None` when absent, corrupt, or stale.
    pub fn load_cache(&self) -> Option<LoginCache> {
        let body = std::fs::read_to_string(&self.cache_path).ok()?;
        let cache: LoginCache = serde_json::from_str(&body).ok()?;
        let now = unix_now();
        if cache.username == self.username
            && !cache.token.is_empty()
            && !cache.recommender_uuid.is_empty()
            && cache.expire_time > now + 60
        {
            Some(cache)
        } else {
            None
        }
    }

    /// Persist a cache entry atomically via a sibling temporary file.
    pub fn save_cache(&self, cache: &LoginCache) {
        let Some(parent) = self.cache_path.parent() else {
            return;
        };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(body) = serde_json::to_string(cache) else {
            return;
        };
        let temp = parent.join(format!(".{}.{}.tmp", cache.username, std::process::id()));
        if std::fs::write(&temp, body).is_ok() {
            let _ = std::fs::rename(&temp, &self.cache_path);
        }
        let _ = std::fs::remove_file(&temp);
    }

    /// Apply a login response, validating the JWT and caching it.
    pub fn apply_login_response(&mut self, response: &serde_json::Value) -> Result<()> {
        let token = response
            .get("token")
            .and_then(|value| value.as_str())
            .filter(|token| !token.is_empty())
            .ok_or_else(|| ServiceError::Auth("login response is missing a token".into()))?;
        let recommender = response
            .get("user")
            .and_then(|user| user.get("recommenderUuid"))
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                ServiceError::Auth("login response is missing a recommender uuid".into())
            })?;
        let expire_time = jwt_expiry(token)
            .ok_or_else(|| ServiceError::Auth("login token is not a valid JWT".into()))?;
        if expire_time <= unix_now() {
            return Err(ServiceError::Auth("login token is already expired".into()));
        }
        let cache = LoginCache {
            token: token.to_string(),
            recommender_uuid: recommender.to_string(),
            expire_time,
            username: self.username.clone(),
        };
        self.save_cache(&cache);
        self.token = Some(cache.token.clone());
        self.recommender_uuid = cache.recommender_uuid.clone();
        Ok(())
    }

    /// Adopt a previously cached token.
    pub fn use_cache(&mut self, cache: LoginCache) {
        self.token = Some(cache.token);
        self.recommender_uuid = cache.recommender_uuid;
    }

    /// The credentials body for `POST auth/me`.
    pub fn credentials(&self) -> serde_json::Value {
        serde_json::json!({ "name": self.username, "password": self.password })
    }
}

fn cache_key(base_url: &str, username: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(base_url.as_bytes());
    hasher.update([0u8]);
    hasher.update(username.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Decode the `exp` claim from a JWT payload segment.
fn jwt_expiry(token: &str) -> Option<i64> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let payload = URL_SAFE_NO_PAD
        .decode(parts[1])
        .or_else(|_| {
            let padded = format!("{}==", parts[1]);
            URL_SAFE_NO_PAD.decode(padded.trim_end_matches('='))
        })
        .ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    claims.get("exp")?.as_i64()
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(exp: i64) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"exp":{exp}}}"#).as_bytes());
        format!("{header}.{payload}.signature")
    }

    #[test]
    fn decodes_expiry_from_jwt() {
        let token = jwt(1_800_000_000);
        assert_eq!(jwt_expiry(&token), Some(1_800_000_000));
        assert_eq!(jwt_expiry("not-a-jwt"), None);
        assert_eq!(jwt_expiry("a.b"), None);
    }

    #[test]
    fn applies_valid_login_response() {
        let dir = std::env::temp_dir().join(format!("asmrone-auth-{}", std::process::id()));
        let mut auth = Auth::new("guest", "guest", "https://api.asmr.one/api/", &dir);
        let response = serde_json::json!({
            "token": jwt(1_800_000_000),
            "user": { "recommenderUuid": "rec-1" }
        });
        auth.apply_login_response(&response).expect("apply");
        assert_eq!(auth.token(), Some(jwt(1_800_000_000).as_str()));
        assert_eq!(auth.recommender_uuid(), "rec-1");
        assert!(auth.cache_path.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_short_lived_tokens() {
        let dir = std::env::temp_dir().join(format!("asmrone-auth2-{}", std::process::id()));
        let mut auth = Auth::new("guest", "guest", "https://api.asmr.one/api/", &dir);
        let response = serde_json::json!({
            "token": jwt(100),
            "user": { "recommenderUuid": "rec-1" }
        });
        assert!(auth.apply_login_response(&response).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cache_key_is_stable_and_unique() {
        let a = cache_key("https://api.asmr.one/api/", "guest");
        let b = cache_key("https://api.asmr.one/api/", "guest");
        let c = cache_key("https://api.asmr.one/api/", "other");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn ignores_stale_cache() {
        let dir = std::env::temp_dir().join(format!("asmrone-auth3-{}", std::process::id()));
        let auth = Auth::new("guest", "guest", "https://api.asmr.one/api/", &dir);
        auth.save_cache(&LoginCache {
            token: "t".into(),
            recommender_uuid: "r".into(),
            expire_time: 1,
            username: "guest".into(),
        });
        assert!(auth.load_cache().is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
