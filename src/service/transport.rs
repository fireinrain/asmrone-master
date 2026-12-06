use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;
use tokio::sync::{Mutex, Semaphore};

use crate::service::error::{Result, ServiceError};

/// HTTP transport with bounded concurrency, rate limiting, and retries.
///
/// Mirrors the Python `HTTPTransport`: at most `limit` in-flight requests,
/// optional requests-per-second throttle, and exponential backoff on
/// connection-level failures.
#[derive(Clone)]
pub struct Transport {
    client: Client,
    /// A client without an overall timeout, for long media transfers.
    ///
    /// `reqwest`'s per-request timeout covers the whole response body, so a
    /// large audio file on a slow link would be cut off mid-transfer. Media
    /// streams instead rely on the connect timeout and per-read stalls.
    media_client: Client,
    base_url: String,
    semaphore: Arc<Semaphore>,
    throttle: Option<Arc<Throttle>>,
}

/// A fixed-interval gate that keeps requests under the configured RPS.
struct Throttle {
    interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl Throttle {
    fn new(rps: f64) -> Option<Self> {
        if rps <= 0.0 || !rps.is_finite() {
            return None;
        }
        Some(Self {
            interval: Duration::from_secs_f64(1.0 / rps),
            last: Mutex::new(None),
        })
    }

    async fn acquire(&self) {
        let mut last = self.last.lock().await;
        if let Some(previous) = *last {
            let elapsed = previous.elapsed();
            if elapsed < self.interval {
                tokio::time::sleep(self.interval - elapsed).await;
            }
        }
        *last = Some(Instant::now());
    }
}

impl Transport {
    /// Build a transport for `base_url` (for example `https://api.asmr.one/api/`).
    pub fn new(
        base_url: impl Into<String>,
        proxy: Option<&str>,
        limit: u32,
        max_rps: f64,
    ) -> Result<Self> {
        if limit == 0 {
            return Err(ServiceError::Network(
                "API concurrency limit must be positive".into(),
            ));
        }
        let mut builder = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(limit as usize);
        let mut media_builder = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(limit as usize);
        if let Some(proxy) = proxy.map(str::trim).filter(|p| !p.is_empty()) {
            let proxy_url = reqwest::Proxy::all(proxy)
                .map_err(|err| ServiceError::Network(format!("invalid proxy: {err}")))?;
            builder = builder.proxy(proxy_url.clone());
            media_builder = media_builder.proxy(proxy_url);
        }
        let client = builder
            .build()
            .map_err(|err| ServiceError::Network(err.to_string()))?;
        let media_client = media_builder
            .build()
            .map_err(|err| ServiceError::Network(err.to_string()))?;
        Ok(Self {
            client,
            media_client,
            base_url: base_url.into(),
            semaphore: Arc::new(Semaphore::new(limit as usize)),
            throttle: Throttle::new(max_rps).map(Arc::new),
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Send a JSON request with retries and a bearer token, if any.
    pub async fn request_json(
        &self,
        method: Method,
        route: &str,
        token: Option<&str>,
        params: Option<&[(String, String)]>,
        body: Option<&Value>,
    ) -> Result<Value> {
        let response = self
            .send(method.clone(), route, token, params, body)
            .await?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|err| ServiceError::Network(err.to_string()))?;
        if !status.is_success() {
            let detail = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| {
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .filter(|detail| !detail.is_empty());
            return Err(ServiceError::Api(match detail {
                Some(detail) => format!(
                    "{} {route} failed with HTTP {}: {detail}",
                    method.as_str(),
                    status.as_u16()
                ),
                None => format!(
                    "{} {route} failed with HTTP {}",
                    method.as_str(),
                    status.as_u16()
                ),
            }));
        }
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            ServiceError::Api(format!("{} {route} returned invalid JSON", method.as_str()))
        })?;
        if let Some(error) = value.get("error")
            && !error.is_null()
            && error.as_str().map(|s| !s.is_empty()).unwrap_or(true)
        {
            return Err(ServiceError::Api(
                error
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| error.to_string()),
            ));
        }
        Ok(value)
    }

    /// Download a binary resource with retries.
    pub async fn request_bytes(
        &self,
        route: &str,
        token: Option<&str>,
        params: Option<&[(String, String)]>,
    ) -> Result<Vec<u8>> {
        let response = self.send(Method::GET, route, token, params, None).await?;
        let status = response.status();
        if !status.is_success() {
            return Err(ServiceError::Api(format!(
                "GET {route} failed with HTTP {}",
                status.as_u16()
            )));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ServiceError::Network(err.to_string()))?;
        Ok(bytes.to_vec())
    }

    /// Stream a resource, returning the raw response for incremental reads.
    pub async fn stream(&self, route: &str, token: Option<&str>) -> Result<reqwest::Response> {
        let url = format!("{}{route}", self.base_url);
        let response = self
            .send_to(SendRequest {
                method: Method::GET,
                url,
                token,
                params: None,
                body: None,
                range_from: None,
                kind: RequestKind::Media,
            })
            .await?;
        let status = response.status();
        if !status.is_success() {
            return Err(ServiceError::Api(format!(
                "GET {route} failed with HTTP {}",
                status.as_u16()
            )));
        }
        Ok(response)
    }

    /// Stream an absolute URL, optionally resuming from byte `from`.
    ///
    /// Media download URLs are absolute, so they bypass the base URL prefix.
    /// A `206 Partial Content` means the server honored the range request; a
    /// `200` means it ignored it and the caller must restart from scratch.
    pub async fn stream_absolute(
        &self,
        url: &str,
        token: Option<&str>,
        from: Option<u64>,
    ) -> Result<reqwest::Response> {
        let response = self
            .send_to(SendRequest {
                method: Method::GET,
                url: url.to_string(),
                token,
                params: None,
                body: None,
                range_from: from,
                kind: RequestKind::Media,
            })
            .await?;
        let status = response.status();
        if status == StatusCode::RANGE_NOT_SATISFIABLE {
            return Ok(response);
        }
        if !status.is_success() {
            return Err(ServiceError::Api(format!(
                "GET {url} failed with HTTP {}",
                status.as_u16()
            )));
        }
        Ok(response)
    }

    async fn send(
        &self,
        method: Method,
        route: &str,
        token: Option<&str>,
        params: Option<&[(String, String)]>,
        body: Option<&Value>,
    ) -> Result<reqwest::Response> {
        let url = format!("{}{route}", self.base_url);
        self.send_to(SendRequest {
            method,
            url,
            token,
            params,
            body,
            range_from: None,
            kind: RequestKind::Api,
        })
        .await
    }

    async fn send_to(&self, spec: SendRequest<'_>) -> Result<reqwest::Response> {
        let SendRequest {
            method,
            url,
            token,
            params,
            body,
            range_from,
            kind,
        } = spec;
        const MAX_ATTEMPTS: u32 = 3;
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            let permit = self
                .semaphore
                .acquire()
                .await
                .map_err(|_| ServiceError::Network("transport is closed".into()))?;
            if let Some(throttle) = &self.throttle {
                throttle.acquire().await;
            }
            let route = url.as_str();
            let client = match kind {
                RequestKind::Api => &self.client,
                RequestKind::Media => &self.media_client,
            };
            let mut request = client.request(method.clone(), url.clone());
            let mut headers = HeaderMap::new();
            if let Some(from) = range_from {
                headers.insert(
                    reqwest::header::RANGE,
                    HeaderValue::from_str(&format!("bytes={from}-"))
                        .map_err(|_| ServiceError::Network("invalid range header".into()))?,
                );
            }
            if let Some(token) = token {
                let value = HeaderValue::from_str(&format!("Bearer {token}"))
                    .map_err(|_| ServiceError::Auth("token contains invalid characters".into()))?;
                headers.insert(reqwest::header::AUTHORIZATION, value);
            }
            request = request.headers(headers);
            if let Some(params) = params {
                request = request.query(params);
            }
            if let Some(body) = body {
                request = request.json(body);
            }
            let outcome = request.send().await;
            drop(permit);
            match outcome {
                Ok(response) => {
                    if response.status() == StatusCode::TOO_MANY_REQUESTS && attempt < MAX_ATTEMPTS
                    {
                        let backoff = backoff_delay(attempt);
                        tokio::time::sleep(backoff).await;
                        continue;
                    }
                    if response.status().is_server_error() && attempt < MAX_ATTEMPTS {
                        let backoff = backoff_delay(attempt);
                        tokio::time::sleep(backoff).await;
                        continue;
                    }
                    return Ok(response);
                }
                Err(err)
                    if (err.is_connect() || err.is_timeout() || err.is_request())
                        && attempt < MAX_ATTEMPTS =>
                {
                    let backoff = backoff_delay(attempt);
                    tracing::warn!(
                        method = method.as_str(),
                        route,
                        attempt,
                        delay_ms = backoff.as_millis() as u64,
                        "retrying request"
                    );
                    tokio::time::sleep(backoff).await;
                }
                Err(err) => {
                    return Err(ServiceError::Network(format!(
                        "{} {route} failed: {err}",
                        method.as_str()
                    )));
                }
            }
        }
    }
}

const USER_AGENT: &str = "asmrone-master (https://github.com/slqy123/ASMRManager)";

/// Which HTTP client a request should use.
///
/// API calls keep a total timeout so a hung server fails fast, while media
/// streams run without one because a large track can legitimately take longer
/// than any fixed deadline on a slow link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Api,
    Media,
}

/// A fully resolved request, keeping the retry loop's signature compact.
struct SendRequest<'a> {
    method: Method,
    url: String,
    token: Option<&'a str>,
    params: Option<&'a [(String, String)]>,
    body: Option<&'a Value>,
    range_from: Option<u64>,
    kind: RequestKind,
}

/// Exponential backoff with jitter, bounded to 30 seconds.
fn backoff_delay(attempt: u32) -> Duration {
    let base = 1u64 << attempt.min(5);
    let jitter = rand::random::<u64>() % 1_000;
    Duration::from_millis((base * 1_000 + jitter).min(30_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_concurrency() {
        assert!(Transport::new("https://example.com", None, 0, 1.0).is_err());
    }

    #[test]
    fn throttle_disabled_for_zero_rps() {
        assert!(Throttle::new(0.0).is_none());
        assert!(Throttle::new(f64::NAN).is_none());
        assert!(Throttle::new(2.0).is_some());
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert!(backoff_delay(1) >= Duration::from_secs(1));
        assert!(backoff_delay(10) <= Duration::from_secs(30));
    }

    #[test]
    fn builds_with_proxy() {
        let transport =
            Transport::new("https://example.com", Some("http://localhost:7890"), 3, 3.0)
                .expect("built");
        assert_eq!(transport.base_url(), "https://example.com");
    }
}
