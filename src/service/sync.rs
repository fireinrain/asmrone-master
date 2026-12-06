use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::domain::id::{id_to_source_name, source_to_id};
use crate::domain::models::{Progress, WorkInfo};
use crate::service::api::{ApiClient, ReviewChanges};
use crate::service::error::{Result, ServiceError};
use crate::storage::db::{Database, StoredWork};

/// Snapshot of the cloud state fetched in one consistent pass.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub reviews: Vec<CloudReview>,
    pub works: Vec<WorkInfo>,
}

/// One review row from the cloud, already validated.
#[derive(Debug, Clone, PartialEq)]
pub struct CloudReview {
    pub local_id: i64,
    pub remote_id: i64,
    pub star: i64,
    pub comment: String,
    pub progress: Option<Progress>,
}

/// Which cloud sections to pull.
#[derive(Debug, Clone, Copy)]
pub struct PullScope {
    pub reviews: bool,
    pub playlists: bool,
}

impl Default for PullScope {
    fn default() -> Self {
        Self {
            reviews: true,
            playlists: false,
        }
    }
}

/// Push a local work's review fields to the cloud.
pub struct SyncService {
    api: Arc<ApiClient>,
    db: Arc<tokio::sync::Mutex<Database>>,
}

impl SyncService {
    pub fn new(api: Arc<ApiClient>, db: Arc<tokio::sync::Mutex<Database>>) -> Self {
        Self { api, db }
    }

    /// Confirm the authenticated account matches the configured one.
    pub async fn identify(&self) -> Result<String> {
        let value = self.api.request_get("auth/me", None).await?;
        let user = value
            .get("user")
            .ok_or_else(|| ServiceError::Auth("auth/me response is missing `user`".into()))?;
        if user.get("loggedIn").and_then(Value::as_bool) != Some(true) {
            return Err(ServiceError::Auth("account is not logged in".into()));
        }
        user.get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ServiceError::Auth("account name is missing".into()))
    }

    /// Validate that a cloud work maps to the given local id.
    async fn verify_work(&self, local_id: i64, remote_id: i64) -> Result<()> {
        if remote_id <= 0 {
            return Err(ServiceError::Api(
                "cloud work mapping is missing; refresh metadata first".into(),
            ));
        }
        let info = self.api.work(remote_id).await?;
        let mapped = source_to_id(&info.source_id)
            .ok_or_else(|| ServiceError::Api(format!("invalid source id `{}`", info.source_id)))?;
        if mapped != local_id || info.id != remote_id {
            return Err(ServiceError::Api(
                "cloud work mapping does not match the local work".into(),
            ));
        }
        Ok(())
    }

    /// Push review changes for a local work to the cloud.
    pub async fn push_review(&self, local_id: i64, changes: ReviewChanges) -> Result<String> {
        self.identify().await?;
        let remote_id = {
            let db = self.db.lock().await;
            db.remote_id_for_local(local_id)?
        };
        let remote_id = remote_id.ok_or_else(|| {
            ServiceError::Api(format!(
                "work {local_id} has no cloud mapping; refresh it first"
            ))
        })?;
        self.verify_work(local_id, remote_id).await?;
        self.api.update_review(remote_id, changes).await
    }

    /// Build review changes from a locally stored work, for selected fields.
    pub fn review_changes(work: &StoredWork, fields: &[ReviewField]) -> ReviewChanges {
        let mut changes = ReviewChanges::default();
        for field in fields {
            match field {
                ReviewField::Star => changes.rating = Some(work.star),
                ReviewField::Comment => changes.review_text = Some(work.comment.clone()),
                ReviewField::Progress => {
                    changes.progress = work.progress.map(Progress::as_str).map(str::to_string)
                }
            }
        }
        changes
    }

    /// Collect every cloud review belonging to the configured account.
    pub async fn pull_reviews(&self) -> Result<Vec<CloudReview>> {
        self.identify().await?;
        let mut reviews = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut page = 1u32;
        let mut total: Option<i64> = None;
        loop {
            let page_data = self.api.reviews(page, 20, None).await?;
            let count = page_data.total_count;
            if let Some(total) = total
                && total != count
            {
                return Err(ServiceError::Api(
                    "cloud pagination changed during collection".into(),
                ));
            }
            total = Some(count);
            for row in &page_data.works {
                let local_id = local_work_id(row)?;
                if !seen.insert(local_id) {
                    return Err(ServiceError::Api("duplicate cloud review mapping".into()));
                }
                reviews.push(parse_cloud_review(row, local_id)?);
            }
            if reviews.len() as i64 >= count {
                break;
            }
            page += 1;
            if page > 10_000 {
                return Err(ServiceError::Api(
                    "cloud review pagination did not terminate".into(),
                ));
            }
        }
        Ok(reviews)
    }

    /// Apply cloud reviews to the local database.
    ///
    /// Reviews are only written for works already present locally, so a pull
    /// never creates metadata the user has not seen.
    pub async fn apply_reviews(&self, reviews: &[CloudReview]) -> Result<usize> {
        self.apply_reviews_with(reviews, &ReviewField::ALL).await
    }

    /// Apply cloud reviews, writing only the selected fields.
    ///
    /// `fields` comes from the `[sync]` config block, so a user who only wants
    /// ratings mirrored does not have their local notes overwritten.
    pub async fn apply_reviews_with(
        &self,
        reviews: &[CloudReview],
        fields: &[ReviewField],
    ) -> Result<usize> {
        let mut db = self.db.lock().await;
        let mut applied = 0usize;
        for review in reviews {
            if db.get_work(review.local_id)?.is_none() {
                continue;
            }
            let star = fields.contains(&ReviewField::Star).then_some(review.star);
            let comment = fields
                .contains(&ReviewField::Comment)
                .then(|| review.comment.clone());
            let progress = fields
                .contains(&ReviewField::Progress)
                .then_some(review.progress);
            if star.is_none() && comment.is_none() && progress.is_none() {
                continue;
            }
            db.set_review(review.local_id, star, comment.as_deref(), progress, false)?;
            applied += 1;
        }
        Ok(applied)
    }

    /// Pull reviews and apply them in one call.
    pub async fn pull_and_apply(&self) -> Result<usize> {
        let reviews = self.pull_reviews().await?;
        self.apply_reviews(&reviews).await
    }
}

/// Review fields that may be pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewField {
    Star,
    Comment,
    Progress,
}

impl ReviewField {
    /// Every review field, used when no `[sync]` selection is configured.
    pub const ALL: [ReviewField; 3] = [
        ReviewField::Star,
        ReviewField::Comment,
        ReviewField::Progress,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "star" | "rating" => Some(ReviewField::Star),
            "comment" | "review_text" => Some(ReviewField::Comment),
            "progress" => Some(ReviewField::Progress),
            _ => None,
        }
    }
}

/// Extract and validate the local id from a cloud work row.
fn local_work_id(row: &Value) -> Result<i64> {
    let source = row
        .get("source_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ServiceError::Api("cloud work is missing `source_id`".into()))?;
    let prefix = &source[..2.min(source.len())];
    if !matches!(prefix, "RJ" | "VJ" | "BJ") {
        return Err(ServiceError::Api("invalid cloud work source id".into()));
    }
    let id = source_to_id(source)
        .ok_or_else(|| ServiceError::Api("invalid cloud work source id".into()))?;
    if id_to_source_name(id).ok().as_deref().map(|name| &name[..2]) != Some(prefix) {
        return Err(ServiceError::Api("invalid cloud work source id".into()));
    }
    Ok(id)
}

/// Parse rating, comment, and progress from a cloud review row.
fn parse_cloud_review(row: &Value, local_id: i64) -> Result<CloudReview> {
    let remote_id = row
        .get("id")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or_else(|| ServiceError::Api("cloud review is missing a valid work id".into()))?;
    let star = match row.get("userRating") {
        None | Some(Value::Null) => 0,
        Some(value) => value
            .as_i64()
            .filter(|star| (0..=5).contains(star))
            .ok_or_else(|| ServiceError::Api("invalid cloud rating".into()))?,
    };
    let comment = match row.get("review_text") {
        None | Some(Value::Null) => String::new(),
        Some(value) => value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ServiceError::Api("invalid cloud comment".into()))?,
    };
    let progress =
        match row.get("progress") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let raw = value
                    .as_str()
                    .ok_or_else(|| ServiceError::Api("invalid cloud listening status".into()))?;
                Some(Progress::parse(raw).ok_or_else(|| {
                    ServiceError::Api(format!("unknown listening status `{raw}`"))
                })?)
            }
        };
    Ok(CloudReview {
        local_id,
        remote_id,
        star,
        comment,
        progress,
    })
}

/// Map local ids to their remote ids for a playlist push.
pub fn remote_map(works: &[StoredWork]) -> BTreeMap<i64, i64> {
    works
        .iter()
        .filter_map(|work| work.remote_id.map(|remote| (work.id, remote)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_local_id_from_cloud_row() {
        let row = json!({ "source_id": "RJ123456", "id": 42 });
        assert_eq!(local_work_id(&row).expect("id"), 123_456);
    }

    #[test]
    fn rejects_bad_source_ids() {
        assert!(local_work_id(&json!({ "source_id": "XX1" })).is_err());
        assert!(local_work_id(&json!({})).is_err());
    }

    #[test]
    fn parses_full_review() {
        let row = json!({
            "id": 42,
            "userRating": 5,
            "review_text": "great",
            "progress": "listened"
        });
        let review = parse_cloud_review(&row, 123_456).expect("review");
        assert_eq!(review.star, 5);
        assert_eq!(review.comment, "great");
        assert_eq!(review.progress, Some(Progress::Listened));
    }

    #[test]
    fn treats_null_review_fields_as_empty() {
        let row = json!({ "id": 42, "userRating": null, "review_text": null, "progress": null });
        let review = parse_cloud_review(&row, 123_456).expect("review");
        assert_eq!(review.star, 0);
        assert!(review.comment.is_empty());
        assert_eq!(review.progress, None);
    }

    #[test]
    fn rejects_out_of_range_rating() {
        let row = json!({ "id": 42, "userRating": 9 });
        assert!(parse_cloud_review(&row, 123_456).is_err());
    }

    #[test]
    fn rejects_unknown_progress() {
        let row = json!({ "id": 42, "progress": "unknown" });
        assert!(parse_cloud_review(&row, 123_456).is_err());
    }

    #[test]
    fn review_changes_respects_selected_fields() {
        let work = StoredWork {
            id: 1,
            remote_id: Some(2),
            title: "t".into(),
            circle_name: "c".into(),
            nsfw: false,
            release_date: None,
            price: 0,
            dl_count: 0,
            has_subtitle: false,
            star: 4,
            comment: "nice".into(),
            progress: Some(Progress::Listened),
            last_review: None,
            notes: String::new(),
            recovery_ready: false,
            held: false,
            stored: false,
            total_size: 0,
            tags: Vec::new(),
            vas: Vec::new(),
            details: None,
        };
        let changes = SyncService::review_changes(&work, &[ReviewField::Star]);
        assert_eq!(changes.rating, Some(4));
        assert!(changes.review_text.is_none());
        assert!(changes.progress.is_none());
    }

    #[test]
    fn review_field_parses_aliases() {
        assert_eq!(ReviewField::parse("star"), Some(ReviewField::Star));
        assert_eq!(ReviewField::parse("comment"), Some(ReviewField::Comment));
        assert_eq!(ReviewField::parse("progress"), Some(ReviewField::Progress));
        assert_eq!(ReviewField::parse("other"), None);
    }
}
