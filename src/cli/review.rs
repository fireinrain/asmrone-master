use anyhow::{Context, Result};
use clap::Args;

use crate::cli::context::AppContext;
use crate::domain::models::Progress;
use crate::service::api::ReviewChanges;
use crate::service::sync::{ReviewField, SyncService};

#[derive(Debug, Args)]
pub struct ReviewArgs {
    /// Work id to review; accepts both RJ ids and remote ids.
    #[arg(value_name = "ID")]
    pub id: i64,

    /// Star rating from 0 to 5.
    #[arg(long, value_name = "STARS")]
    pub star: Option<i64>,

    /// Review text to store.
    #[arg(long, value_name = "TEXT")]
    pub comment: Option<String>,

    /// Listening status: listening, listened, re-listen, postponed, or none.
    #[arg(long, value_name = "STATUS")]
    pub progress: Option<String>,

    /// Also push the change to the cloud after saving locally.
    #[arg(long)]
    pub push: bool,

    /// Only push, without changing anything locally.
    #[arg(long, conflicts_with_all = ["star", "comment", "progress"])]
    pub push_only: bool,
}

pub async fn run(ctx: &AppContext, args: ReviewArgs) -> Result<()> {
    let local_id = ctx.resolve_local(args.id).await?;
    let progress = match &args.progress {
        Some(raw) => Some(parse_progress(raw)?),
        None => None,
    };

    if !args.push_only {
        {
            let mut db = ctx.db.lock().await;
            db.set_review(
                local_id,
                args.star,
                args.comment.as_deref(),
                progress,
                false,
            )?;
        }
        println!("RJ{local_id}: review saved locally");
    }

    if args.push || args.push_only {
        let fields = selected_fields(&args);
        if fields.is_empty() {
            anyhow::bail!("nothing to push; pass --star, --comment, or --progress");
        }
        let changes = {
            let db = ctx.db.lock().await;
            let work = db
                .get_work(local_id)?
                .with_context(|| format!("work {local_id} is not stored locally"))?;
            SyncService::review_changes(&work, &fields)
        };
        let service = ctx.sync_service();
        let message = service.push_review(local_id, changes).await?;
        println!("RJ{local_id}: cloud response: {message}");
    }
    Ok(())
}

fn selected_fields(args: &ReviewArgs) -> Vec<ReviewField> {
    let mut fields = Vec::new();
    if args.star.is_some() {
        fields.push(ReviewField::Star);
    }
    if args.comment.is_some() {
        fields.push(ReviewField::Comment);
    }
    if args.progress.is_some() {
        fields.push(ReviewField::Progress);
    }
    fields
}

fn parse_progress(raw: &str) -> Result<Option<Progress>> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed.is_empty() {
        return Ok(None);
    }
    Progress::parse(trimmed)
        .map(Some)
        .with_context(|| format!("unknown listening status `{trimmed}`"))
}

/// Build review changes directly from CLI values, used by tests.
#[allow(dead_code)]
fn changes_from_args(args: &ReviewArgs) -> ReviewChanges {
    ReviewChanges {
        rating: args.star,
        review_text: args.comment.clone(),
        progress: args.progress.clone(),
    }
}
