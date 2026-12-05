//! Live tests against the real asmr.one API.
//!
//! These hit the network and are therefore marked `#[ignore]`. Run them
//! explicitly when a proxy is reachable:
//!
//! ```text
//! ASMRONE_LIVE_PROXY=http://127.0.0.1:7890 \
//!   cargo test --test live_api -- --ignored --nocapture
//! ```
//!
//! Without `ASMRONE_LIVE_PROXY` the tests fall back to a direct connection,
//! which only works in regions where asmr.one is reachable without a proxy.

use asmrone_master::service::api::{ApiClient, BrowseParams, Order};
use asmrone_master::service::tracks::flatten_tracks;

fn proxy() -> Option<String> {
    std::env::var("ASMRONE_LIVE_PROXY").ok()
}

fn cache_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("asmrone-live-cache");
    std::fs::create_dir_all(&dir).ok();
    dir
}

fn client() -> ApiClient {
    ApiClient::from_config(
        "https://api.asmr.one/api/",
        "guest",
        "guest",
        proxy().as_deref(),
        3,
        3.0,
        cache_dir(),
    )
    .expect("client builds")
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn login_returns_a_usable_token() {
    let client = client();
    client.authenticate().await.expect("login succeeds");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn works_page_parses() {
    let client = client();
    let params = BrowseParams::new(1, 3, false, Order::CreateDate, false);
    let page = client.works(&params).await.expect("works succeeds");
    assert!(!page.works.is_empty(), "expected at least one work");
    assert!(page.total_count > 0, "expected a positive total count");
    let first = &page.works[0];
    assert!(first.get("id").and_then(|v| v.as_i64()).is_some());
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn work_detail_parses_into_model() {
    let client = client();
    let page = client
        .works(&BrowseParams::new(1, 1, false, Order::CreateDate, false))
        .await
        .expect("works succeeds");
    let id = page.works[0]
        .get("id")
        .and_then(|v| v.as_i64())
        .expect("id");
    let work = client.work(id).await.expect("work detail succeeds");
    assert_eq!(work.id, id);
    assert!(!work.source_id.is_empty(), "source_id must be present");
    assert!(!work.title.is_empty(), "title must be present");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn tracks_flatten_into_files() {
    let client = client();
    let page = client
        .works(&BrowseParams::new(1, 1, false, Order::CreateDate, false))
        .await
        .expect("works succeeds");
    let id = page.works[0]
        .get("id")
        .and_then(|v| v.as_i64())
        .expect("id");
    let tracks = client.tracks(id).await.expect("tracks succeeds");
    let files = flatten_tracks(&tracks, &[]);
    assert!(!files.is_empty(), "expected at least one downloadable file");
    assert!(
        files.iter().all(|file| file.url.starts_with("http")),
        "every file needs an absolute media URL"
    );
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn cover_returns_jpeg_bytes() {
    let client = client();
    let page = client
        .works(&BrowseParams::new(1, 1, false, Order::CreateDate, false))
        .await
        .expect("works succeeds");
    let id = page.works[0]
        .get("id")
        .and_then(|v| v.as_i64())
        .expect("id");
    let bytes = client.cover(id).await.expect("cover succeeds");
    assert!(bytes.len() > 1000, "cover should be a real image");
    assert_eq!(&bytes[..2], b"\xFF\xD8", "cover should be JPEG");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn tags_endpoint_returns_a_list() {
    let client = client();
    let tags = client.all_tags().await.expect("tags succeeds");
    assert!(tags.is_array(), "tags payload should be an array");
    assert!(!tags.as_array().expect("array").is_empty());
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn search_with_a_filter_returns_works() {
    let client = client();
    let params = BrowseParams::new(1, 3, false, Order::CreateDate, false);
    let query = asmrone_master::service::api::build_search_query(
        "",
        "tag",
        &["纯爱".to_string()],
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
    .expect("filter built");
    let page = client
        .search(&query, &params)
        .await
        .expect("search succeeds");
    assert!(!page.works.is_empty(), "expected search hits");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn recommend_and_popular_return_works() {
    let client = client();
    let popular = client.popular(1).await.expect("popular succeeds");
    assert!(!popular.works.is_empty(), "expected popular works");
    let recommended = client
        .recommend(1)
        .await
        .expect("recommend succeeds after login");
    assert!(!recommended.works.is_empty(), "expected recommended works");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn media_url_streams_the_first_kilobytes() {
    let client = client();
    let page = client
        .works(&BrowseParams::new(1, 5, false, Order::CreateDate, false))
        .await
        .expect("works succeeds");
    let mut picked = None;
    for work in &page.works {
        let id = work.get("id").and_then(|v| v.as_i64()).expect("id");
        let tracks = client.tracks(id).await.expect("tracks");
        let files = flatten_tracks(&tracks, &[]);
        if let Some(file) = files.into_iter().find(|f| f.is_media()) {
            picked = Some(file);
            break;
        }
    }
    let file = picked.expect("at least one media file across five works");
    let response = client
        .transport_handle()
        .stream_absolute(&file.url, None, None)
        .await
        .expect("media stream opens");
    use futures_util::StreamExt;
    let mut stream = response.bytes_stream();
    let first = stream
        .next()
        .await
        .expect("at least one chunk")
        .expect("chunk decodes");
    assert!(!first.is_empty(), "media chunk should carry bytes");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn reviews_page_parses() {
    let client = client();
    let page = client.reviews(1, 5, None).await.expect("reviews succeeds");
    assert!(page.total_count >= 0, "total count must be readable");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn playlists_endpoint_returns_pages() {
    let client = client();
    let (items, total) = client
        .playlists(1, 5, "all")
        .await
        .expect("playlists succeeds");
    assert!(total >= 0, "pagination total must be readable");
    assert!(items.len() <= 5, "page size must be respected");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn playlist_works_reads_a_public_playlist() {
    let client = client();
    let (items, _) = client
        .playlists(1, 5, "all")
        .await
        .expect("playlists succeeds");
    let Some(first) = items.first() else {
        return;
    };
    let works = client
        .playlist_works(&first.id, 1, 5)
        .await
        .expect("playlist works succeeds");
    assert!(works.total_count >= 0, "total count must be readable");
}

#[tokio::test]
#[ignore = "requires network access to asmr.one"]
async fn review_write_round_trip_updates_the_cloud() {
    let client = client();
    client.authenticate().await.expect("login succeeds");
    let page = client
        .works(&BrowseParams::new(1, 1, false, Order::CreateDate, false))
        .await
        .expect("works succeeds");
    let id = page.works[0]
        .get("id")
        .and_then(|v| v.as_i64())
        .expect("id");
    let changes = asmrone_master::service::api::ReviewChanges {
        rating: Some(5),
        ..Default::default()
    };
    let message = client
        .update_review(id, changes)
        .await
        .expect("review write succeeds");
    assert!(!message.is_empty(), "server should acknowledge the write");
    let revert = asmrone_master::service::api::ReviewChanges {
        rating: Some(0),
        ..Default::default()
    };
    client
        .update_review(id, revert)
        .await
        .expect("review revert succeeds");
}
