use std::path::PathBuf;
use std::sync::Arc;

use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::domain::models::{PlaylistItem, WorkInfo};
use crate::service::auth::{Auth, SessionInfo};
use crate::service::error::{Result, ServiceError};
use crate::service::transport::Transport;

/// Sort keys accepted by the works/search endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    CreateDate,
    Rating,
    Release,
    DlCount,
    Price,
    RateAverage,
    ReviewCount,
    Id,
    Nsfw,
    Random,
}

impl Order {
    /// Every sort key, in the order shell completion should list them.
    pub const ALL: [Order; 10] = [
        Order::CreateDate,
        Order::Rating,
        Order::Release,
        Order::DlCount,
        Order::Price,
        Order::RateAverage,
        Order::ReviewCount,
        Order::Id,
        Order::Nsfw,
        Order::Random,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Order::CreateDate => "create_date",
            Order::Rating => "rating",
            Order::Release => "release",
            Order::DlCount => "dl_count",
            Order::Price => "price",
            Order::RateAverage => "rate_average_2dp",
            Order::ReviewCount => "review_count",
            Order::Id => "id",
            Order::Nsfw => "nsfw",
            Order::Random => "random",
        }
    }

    /// Parse a sort key as printed by [`Order::as_str`].
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "create_date" => Order::CreateDate,
            "rating" => Order::Rating,
            "release" => Order::Release,
            "dl_count" => Order::DlCount,
            "price" => Order::Price,
            "rate_average_2dp" => Order::RateAverage,
            "review_count" => Order::ReviewCount,
            "id" => Order::Id,
            "nsfw" => Order::Nsfw,
            "random" => Order::Random,
            _ => return None,
        })
    }
}

/// Pagination and sorting for list/search requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseParams {
    pub page: u32,
    pub page_size: u32,
    pub subtitle: bool,
    pub order: Order,
    pub asc: bool,
}

impl BrowseParams {
    pub fn new(page: u32, page_size: u32, subtitle: bool, order: Order, asc: bool) -> Self {
        Self {
            page,
            page_size,
            subtitle,
            order,
            asc,
        }
    }

    /// Query pairs in the exact shape the Python client sends.
    pub fn query(&self) -> Vec<(String, String)> {
        vec![
            ("page".to_string(), self.page.to_string()),
            ("pageSize".to_string(), self.page_size.to_string()),
            ("subtitle".to_string(), i32::from(self.subtitle).to_string()),
            ("order".to_string(), self.order.as_str().to_string()),
            (
                "sort".to_string(),
                if self.asc { "asc" } else { "desc" }.to_string(),
            ),
        ]
    }
}

/// A page of works plus the total count.
#[derive(Debug, Clone)]
pub struct WorkPage {
    pub works: Vec<Value>,
    pub total_count: i64,
}

/// Build the search filter string the API expects.
///
/// Mirrors the Python `search`: every term is wrapped in `$...$`, and the
/// whole expression has `/` escaped so it survives the URL path.
#[allow(clippy::too_many_arguments)]
pub fn build_search_query(
    text: &str,
    tagger: &str,
    tags: &[String],
    no_tags: &[String],
    vas: &[String],
    no_vas: &[String],
    circle: Option<&str>,
    no_circle: &[String],
    age: Option<&str>,
    no_age: &[String],
    lang: Option<&str>,
    no_lang: &[String],
    rate: (Option<f64>, Option<f64>),
    sell: (Option<i64>, Option<i64>),
    price: (Option<i64>, Option<i64>),
    duration: (Option<&str>, Option<&str>),
) -> Option<String> {
    let mut filters = Vec::new();
    for tag in tags {
        filters.push(format!("${tagger}:{tag}$"));
    }
    for tag in no_tags {
        filters.push(format!("$-{tagger}:{tag}$"));
    }
    for va in vas {
        filters.push(format!("$va:{va}$"));
    }
    for va in no_vas {
        filters.push(format!("$-va:{va}$"));
    }
    for circle in no_circle {
        filters.push(format!("$-circle:{circle}$"));
    }
    for age in no_age {
        filters.push(format!("$-age:{age}$"));
    }
    for lang in no_lang {
        filters.push(format!("$-lang:{lang}$"));
    }
    for (name, lower, upper) in [
        (
            "rate",
            rate.0.map(|v| v.to_string()),
            rate.1.map(|v| v.to_string()),
        ),
        (
            "sell",
            sell.0.map(|v| v.to_string()),
            sell.1.map(|v| v.to_string()),
        ),
        (
            "price",
            price.0.map(|v| v.to_string()),
            price.1.map(|v| v.to_string()),
        ),
        (
            "duration",
            duration.0.map(str::to_string),
            duration.1.map(str::to_string),
        ),
    ] {
        if let Some(lower) = lower {
            filters.push(format!("${name}:{lower}$"));
        }
        if let Some(upper) = upper {
            filters.push(format!("$-{name}:{upper}$"));
        }
    }
    if let Some(circle) = circle.filter(|c| !c.is_empty()) {
        filters.push(format!("$circle:{circle}$"));
    }
    if let Some(age) = age.filter(|a| !a.is_empty()) {
        filters.push(format!("$age:{age}$"));
    }
    if let Some(lang) = lang.filter(|l| !l.is_empty()) {
        filters.push(format!("$lang:{lang}$"));
    }
    if !text.is_empty() {
        filters.push(text.to_string());
    }
    if filters.is_empty() {
        return None;
    }
    Some(filters.join(" ").replace('/', "%2F"))
}

/// A thin client over the asmr.one HTTP API.
///
/// The client owns login state and refreshes it lazily, so callers never
/// handle tokens directly.
pub struct ApiClient {
    transport: Transport,
    auth: Arc<Mutex<Auth>>,
}

impl ApiClient {
    pub fn new(transport: Transport, auth: Auth) -> Self {
        Self {
            transport,
            auth: Arc::new(Mutex::new(auth)),
        }
    }

    /// Build a client from the resolved configuration.
    pub fn from_config(
        base_url: &str,
        username: &str,
        password: &str,
        proxy: Option<&str>,
        limit: u32,
        rps: f64,
        cache_dir: PathBuf,
    ) -> Result<Self> {
        let transport = Transport::new(base_url, proxy, limit, rps)?;
        let auth = Auth::new(username, password, base_url, &cache_dir);
        Ok(Self::new(transport, auth))
    }

    pub fn base_url(&self) -> &str {
        self.transport.base_url()
    }

    /// A cloneable handle to the shared transport, for file downloads.
    pub fn transport_handle(&self) -> Transport {
        self.transport.clone()
    }

    /// Ensure a valid token is present, logging in only when needed.
    pub async fn authenticate(&self) -> Result<()> {
        let cached = {
            let auth = self.auth.lock().await;
            if auth.token().is_some() {
                return Ok(());
            }
            auth.load_cache()
        };
        if let Some(cache) = cached {
            let mut auth = self.auth.lock().await;
            auth.use_cache(cache);
            return Ok(());
        }
        let credentials = {
            let auth = self.auth.lock().await;
            auth.credentials()
        };
        let response = self
            .transport
            .request_json(Method::POST, "auth/me", None, None, Some(&credentials))
            .await?;
        let mut auth = self.auth.lock().await;
        auth.apply_login_response(&response)
    }

    async fn token(&self) -> Result<Option<String>> {
        let auth = self.auth.lock().await;
        Ok(auth.token().map(str::to_string))
    }

    /// Ensure a token exists, then describe the current session.
    pub async fn session(&self) -> Result<SessionInfo> {
        self.authenticate().await?;
        let auth = self.auth.lock().await;
        Ok(auth.session_info())
    }

    /// Clear the cached token so the next request performs a fresh login.
    pub async fn logout(&self) -> bool {
        let mut auth = self.auth.lock().await;
        auth.logout()
    }

    /// Raw GET used by the sync layer, which validates its own payloads.
    pub async fn request_get(
        &self,
        route: &str,
        params: Option<Vec<(String, String)>>,
    ) -> Result<Value> {
        self.get(route, params).await
    }

    async fn get(&self, route: &str, params: Option<Vec<(String, String)>>) -> Result<Value> {
        self.authenticate().await?;
        let token = self.token().await?;
        self.transport
            .request_json(
                Method::GET,
                route,
                token.as_deref(),
                params.as_deref(),
                None,
            )
            .await
    }

    async fn post(&self, route: &str, body: Value) -> Result<Value> {
        self.authenticate().await?;
        let token = self.token().await?;
        self.transport
            .request_json(Method::POST, route, token.as_deref(), None, Some(&body))
            .await
    }

    async fn put(&self, route: &str, params: Vec<(String, String)>, body: Value) -> Result<Value> {
        self.authenticate().await?;
        let token = self.token().await?;
        self.transport
            .request_json(
                Method::PUT,
                route,
                token.as_deref(),
                Some(&params),
                Some(&body),
            )
            .await
    }

    /// Fetch a work's details, preserving unknown fields in `raw`.
    pub async fn work(&self, remote_id: i64) -> Result<WorkInfo> {
        if remote_id <= 0 {
            return Err(ServiceError::Api(format!("invalid work id {remote_id}")));
        }
        let value = self.get(&format!("work/{remote_id}"), None).await?;
        serde_json::from_value(value)
            .map_err(|err| ServiceError::Api(format!("invalid work payload: {err}")))
    }

    /// Fetch a work's raw JSON payload.
    pub async fn work_raw(&self, remote_id: i64) -> Result<Value> {
        self.get(&format!("work/{remote_id}"), None).await
    }

    /// Fetch the file tree for a work (`tracks/{id}?v=2`).
    pub async fn tracks(&self, remote_id: i64) -> Result<Vec<Value>> {
        let value = self
            .get(
                &format!("tracks/{remote_id}"),
                Some(vec![("v".to_string(), "2".to_string())]),
            )
            .await?;
        match value {
            Value::Array(items) => Ok(items),
            _ => Err(ServiceError::Api(
                "tracks endpoint returned an unexpected shape".into(),
            )),
        }
    }

    /// Fetch the cover image bytes.
    pub async fn cover(&self, remote_id: i64) -> Result<Vec<u8>> {
        self.authenticate().await?;
        let token = self.token().await?;
        self.transport
            .request_bytes(
                &format!("cover/{remote_id}.jpg"),
                token.as_deref(),
                Some(&[("type".to_string(), "main".to_string())]),
            )
            .await
    }

    /// List works with pagination and sorting.
    pub async fn works(&self, params: &BrowseParams) -> Result<WorkPage> {
        let value = self.get("works", Some(params.query())).await?;
        parse_work_page(&value)
    }

    /// Search with a pre-built filter expression.
    pub async fn search(&self, query: &str, params: &BrowseParams) -> Result<WorkPage> {
        let value = self
            .get(&format!("search/{query}"), Some(params.query()))
            .await?;
        parse_work_page(&value)
    }

    pub async fn recommend(&self, page: u32) -> Result<WorkPage> {
        self.authenticate().await?;
        let recommender_uuid = {
            let auth = self.auth.lock().await;
            auth.recommender_uuid().to_string()
        };
        if recommender_uuid.is_empty() {
            return Err(ServiceError::Auth(
                "login did not return a recommender uuid; recommendations are unavailable".into(),
            ));
        }
        let body = json!({
            "keyword": " ",
            "recommenderUuid": recommender_uuid,
            "page": page,
            "subtitle": 0,
            "localSubtitledWorks": [],
            "withPlaylistStatus": [],
        });
        let value = self.post("recommender/recommend-for-user", body).await?;
        parse_work_page(&value)
    }

    pub async fn popular(&self, page: u32) -> Result<WorkPage> {
        let body = json!({
            "keyword": " ",
            "page": page,
            "subtitle": 0,
            "localSubtitledWorks": [],
            "withPlaylistStatus": [],
        });
        let value = self.post("recommender/popular", body).await?;
        parse_work_page(&value)
    }

    /// Fetch a page of reviews for the logged-in user.
    pub async fn reviews(
        &self,
        page: u32,
        page_size: u32,
        progress: Option<&str>,
    ) -> Result<WorkPage> {
        if page == 0 || page_size == 0 {
            return Err(ServiceError::Api(
                "review page and page size must be positive".into(),
            ));
        }
        let mut params = vec![
            ("order".to_string(), "id".to_string()),
            ("sort".to_string(), "asc".to_string()),
            ("page".to_string(), page.to_string()),
            ("pageSize".to_string(), page_size.to_string()),
        ];
        if let Some(progress) = progress {
            params.push(("filter".to_string(), progress.to_string()));
        }
        let value = self.get("review", Some(params)).await?;
        parse_work_page(&value)
    }

    /// Push rating/comment/progress changes to the cloud.
    pub async fn update_review(&self, remote_id: i64, changes: ReviewChanges) -> Result<String> {
        if remote_id <= 0 {
            return Err(ServiceError::Api(format!("invalid work id {remote_id}")));
        }
        if changes.is_empty() {
            return Err(ServiceError::Api("review changes must not be empty".into()));
        }
        if let Some(rating) = changes.rating
            && !(0..=5).contains(&rating)
        {
            return Err(ServiceError::Api(format!(
                "rating must be 0..=5, got {rating}"
            )));
        }
        let mut body = serde_json::Map::new();
        body.insert("work_id".to_string(), json!(remote_id));
        if let Some(rating) = changes.rating {
            body.insert("rating".to_string(), json!(rating));
        }
        if let Some(text) = &changes.review_text {
            body.insert("review_text".to_string(), json!(text));
        }
        if let Some(progress) = &changes.progress {
            body.insert("progress".to_string(), json!(progress));
        }
        let value = self
            .put(
                "review",
                vec![("starOnly".to_string(), "false".to_string())],
                Value::Object(body),
            )
            .await?;
        value
            .get("message")
            .and_then(|message| message.as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                ServiceError::Api(
                    "invalid review acknowledgement; the remote outcome may be unknown".into(),
                )
            })
    }

    pub async fn playlists(
        &self,
        page: u32,
        page_size: u32,
        filter_by: &str,
    ) -> Result<(Vec<PlaylistItem>, i64)> {
        let value = self
            .get(
                "playlist/get-playlists",
                Some(vec![
                    ("page".to_string(), page.to_string()),
                    ("pageSize".to_string(), page_size.to_string()),
                    ("filterBy".to_string(), filter_by.to_string()),
                ]),
            )
            .await?;
        let playlists = value
            .get("playlists")
            .and_then(|list| list.as_array())
            .ok_or_else(|| ServiceError::Api("playlist response is missing `playlists`".into()))?;
        let mut items = Vec::with_capacity(playlists.len());
        for item in playlists {
            items.push(
                serde_json::from_value(item.clone())
                    .map_err(|err| ServiceError::Api(format!("invalid playlist entry: {err}")))?,
            );
        }
        let total = value
            .get("pagination")
            .and_then(|p| p.get("totalCount"))
            .and_then(|count| count.as_i64())
            .ok_or_else(|| {
                ServiceError::Api("playlist response is missing a total count".into())
            })?;
        Ok((items, total))
    }

    pub async fn create_playlist(
        &self,
        name: &str,
        description: &str,
        privacy: i64,
        works: &[i64],
    ) -> Result<String> {
        let value = self
            .post(
                "playlist/create-playlist",
                json!({
                    "name": name,
                    "description": description,
                    "privacy": privacy,
                    "locale": "zh-CN",
                    "works": works,
                }),
            )
            .await?;
        value
            .get("id")
            .and_then(|id| id.as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                ServiceError::Api("invalid playlist id; creation may have succeeded".into())
            })
    }

    pub async fn add_playlist_works(&self, playlist_id: &str, works: &[i64]) -> Result<()> {
        self.post(
            "playlist/add-works-to-playlist",
            json!({ "id": playlist_id, "works": works }),
        )
        .await?;
        Ok(())
    }

    pub async fn remove_playlist_works(&self, playlist_id: &str, works: &[i64]) -> Result<()> {
        self.post(
            "playlist/remove-works-from-playlist",
            json!({ "id": playlist_id, "works": works }),
        )
        .await?;
        Ok(())
    }

    pub async fn playlist_works(
        &self,
        playlist_id: &str,
        page: u32,
        page_size: u32,
    ) -> Result<WorkPage> {
        let value = self
            .get(
                "playlist/get-playlist-works",
                Some(vec![
                    ("id".to_string(), playlist_id.to_string()),
                    ("page".to_string(), page.to_string()),
                    ("pageSize".to_string(), page_size.to_string()),
                ]),
            )
            .await?;
        parse_work_page(&value)
    }

    pub async fn delete_playlist(&self, playlist_id: &str) -> Result<()> {
        self.post("playlist/delete-playlist", json!({ "id": playlist_id }))
            .await?;
        Ok(())
    }

    pub async fn all_tags(&self) -> Result<Value> {
        self.get("tags/", None).await
    }

    pub async fn attach_tags(&self, tag_ids: &[i64], remote_id: i64) -> Result<()> {
        self.post(
            "vote/attach-tags-to-work",
            json!({ "tagIDs": tag_ids, "workID": remote_id }),
        )
        .await?;
        Ok(())
    }

    /// Vote a tag up (`up=true`) or down on a work.
    pub async fn vote_tag(&self, tag_id: i64, remote_id: i64, up: bool) -> Result<()> {
        let status = if up { 1 } else { 2 };
        self.post(
            "vote/vote-work-tag",
            json!({ "status": status, "tagID": tag_id, "workID": remote_id }),
        )
        .await?;
        Ok(())
    }

    /// Ask the server whether a local file's xxh128 digest matches its record.
    pub async fn verify_file_hash(&self, file_id: i64, hash: &str) -> Result<bool> {
        let response = self
            .post(
                "media/verify-workfile-hash",
                json!({
                    "fileId": file_id,
                    "hash": hash.to_lowercase(),
                    "UA": crate::service::auth::USER_AGENT,
                    "processorName": "Native",
                }),
            )
            .await?;
        Ok(response
            .get("result")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }
}

/// Fields that may be pushed when updating a review.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewChanges {
    pub rating: Option<i64>,
    pub review_text: Option<String>,
    pub progress: Option<String>,
}

impl ReviewChanges {
    pub fn is_empty(&self) -> bool {
        self.rating.is_none() && self.review_text.is_none() && self.progress.is_none()
    }
}

fn parse_work_page(value: &Value) -> Result<WorkPage> {
    let works = value
        .get("works")
        .and_then(|works| works.as_array())
        .ok_or_else(|| ServiceError::Api("response is missing a `works` array".into()))?
        .clone();
    let total_count = value
        .get("pagination")
        .and_then(|pagination| pagination.get("totalCount"))
        .and_then(|count| count.as_i64())
        .unwrap_or(works.len() as i64);
    Ok(WorkPage { works, total_count })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_query_matches_api_shape() {
        let params = BrowseParams::new(2, 20, true, Order::Release, false);
        let query = params.query();
        assert_eq!(query[0], ("page".to_string(), "2".to_string()));
        assert_eq!(query[1], ("pageSize".to_string(), "20".to_string()));
        assert_eq!(query[2], ("subtitle".to_string(), "1".to_string()));
        assert_eq!(query[3], ("order".to_string(), "release".to_string()));
        assert_eq!(query[4], ("sort".to_string(), "desc".to_string()));
    }

    #[test]
    fn search_query_returns_none_when_empty() {
        assert!(
            build_search_query(
                "",
                "tag",
                &[],
                &[],
                &[],
                &[],
                None,
                &[],
                None,
                &[],
                None,
                &[],
                (None, None),
                (None, None),
                (None, None),
                (None, None)
            )
            .is_none()
        );
    }

    #[test]
    fn search_query_builds_filters() {
        let query = build_search_query(
            "keyword",
            "tag",
            &["a".to_string()],
            &["b".to_string()],
            &["cv".to_string()],
            &[],
            Some("circle"),
            &["bad".to_string()],
            None,
            &[],
            None,
            &[],
            (Some(4.0), Some(5.0)),
            (None, Some(100)),
            (None, None),
            (None, None),
        )
        .expect("non-empty");
        assert!(query.contains("$tag:a$"));
        assert!(query.contains("$-tag:b$"));
        assert!(query.contains("$va:cv$"));
        assert!(query.contains("$circle:circle$"));
        assert!(query.contains("$-circle:bad$"));
        assert!(query.contains("$rate:4$"));
        assert!(query.contains("$-rate:5$"));
        assert!(query.contains("$-sell:100$"));
        assert!(query.ends_with("keyword"));
    }

    #[test]
    fn search_query_escapes_slashes() {
        let query = build_search_query(
            "a/b",
            "tag",
            &[],
            &[],
            &[],
            &[],
            None,
            &[],
            None,
            &[],
            None,
            &[],
            (None, None),
            (None, None),
            (None, None),
            (None, None),
        )
        .expect("non-empty");
        assert_eq!(query, "a%2Fb");
    }

    #[test]
    fn parses_work_page() {
        let value = json!({
            "works": [ { "id": 1 }, { "id": 2 } ],
            "pagination": { "totalCount": 7 }
        });
        let page = parse_work_page(&value).expect("page");
        assert_eq!(page.works.len(), 2);
        assert_eq!(page.total_count, 7);
    }

    #[test]
    fn rejects_page_without_works() {
        let value = json!({ "pagination": { "totalCount": 0 } });
        assert!(parse_work_page(&value).is_err());
    }

    #[test]
    fn review_changes_empty_detection() {
        assert!(ReviewChanges::default().is_empty());
        assert!(
            !ReviewChanges {
                rating: Some(5),
                ..Default::default()
            }
            .is_empty()
        );
    }
}
