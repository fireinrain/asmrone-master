use anyhow::Result;
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;
use crate::service::sync::{ReviewField, SyncService};

#[derive(Debug, Args)]
pub struct SyncArgs {
    #[command(subcommand)]
    pub command: SyncCommand,
}

#[derive(Debug, Subcommand)]
pub enum SyncCommand {
    /// Pull reviews from the cloud and merge them into the local database.
    Pull {
        /// Override the `[sync]` config and pull every review field.
        #[arg(long)]
        all: bool,
    },
    /// Push every stored work's review fields to the cloud.
    Push {
        /// Work ids to push; defaults to all works with review data.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
        /// Override the `[sync]` config and push every review field.
        #[arg(long)]
        all: bool,
    },
    /// Print the authenticated account name.
    Whoami,
}

pub async fn run(ctx: &AppContext, args: SyncArgs) -> Result<()> {
    let service = ctx.sync_service();
    match args.command {
        SyncCommand::Pull { all } => {
            let fields = sync_fields(ctx, all);
            let reviews = service.pull_reviews().await?;
            let updated = service.apply_reviews_with(&reviews, &fields).await?;
            println!("pulled {updated} review(s) from the cloud");
        }
        SyncCommand::Push { ids, all } => push(ctx, &service, ids, sync_fields(ctx, all)).await?,
        SyncCommand::Whoami => {
            let name = service.identify().await?;
            println!("{name}");
        }
    }
    Ok(())
}

/// Which review fields the `[sync]` block enables.
///
/// An empty selection means "nothing configured"; falling back to every field
/// keeps `asmrone-master sync pull` useful out of the box instead of silently doing
/// nothing, while an explicit `--all` always wins.
fn sync_fields(ctx: &AppContext, all: bool) -> Vec<ReviewField> {
    if all {
        return ReviewField::ALL.to_vec();
    }
    let sync = &ctx.config.sync;
    let mut fields = Vec::new();
    if sync.star {
        fields.push(ReviewField::Star);
    }
    if sync.comment {
        fields.push(ReviewField::Comment);
    }
    if sync.progress {
        fields.push(ReviewField::Progress);
    }
    if fields.is_empty() {
        ReviewField::ALL.to_vec()
    } else {
        fields
    }
}

async fn push(
    ctx: &AppContext,
    service: &SyncService,
    ids: Vec<i64>,
    fields: Vec<ReviewField>,
) -> Result<()> {
    let targets = if ids.is_empty() {
        let db = ctx.db.lock().await;
        db.list_works(u32::MAX, false, false)?
    } else {
        let mut works = Vec::with_capacity(ids.len());
        let db = ctx.db.lock().await;
        for id in ids {
            if let Some(work) = db.find_work(id)? {
                works.push(work);
            }
        }
        works
    };
    let mut pushed = 0usize;
    for work in &targets {
        if work.remote_id.is_none() {
            continue;
        }
        if work.star == 0 && work.comment.is_empty() && work.progress.is_none() {
            continue;
        }
        let changes = SyncService::review_changes(work, &fields);
        match service.push_review(work.id, changes).await {
            Ok(_) => pushed += 1,
            Err(err) => eprintln!("{}: {err}", crate::cli::label(work.id)),
        }
    }
    println!("pushed {pushed} review(s) to the cloud");
    Ok(())
}
