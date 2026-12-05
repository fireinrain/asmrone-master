use anyhow::Result;
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;
use crate::service::sync::SyncService;

#[derive(Debug, Args)]
pub struct SyncArgs {
    #[command(subcommand)]
    pub command: SyncCommand,
}

#[derive(Debug, Subcommand)]
pub enum SyncCommand {
    /// Pull reviews from the cloud and merge them into the local database.
    Pull,
    /// Push every stored work's review fields to the cloud.
    Push {
        /// Work ids to push; defaults to all works with review data.
        #[arg(value_name = "ID")]
        ids: Vec<i64>,
    },
    /// Print the authenticated account name.
    Whoami,
}

pub async fn run(ctx: &AppContext, args: SyncArgs) -> Result<()> {
    let service = ctx.sync_service();
    match args.command {
        SyncCommand::Pull => {
            let updated = service.pull_and_apply().await?;
            println!("pulled {updated} review(s) from the cloud");
        }
        SyncCommand::Push { ids } => push(ctx, &service, ids).await?,
        SyncCommand::Whoami => {
            let name = service.identify().await?;
            println!("{name}");
        }
    }
    Ok(())
}

async fn push(ctx: &AppContext, service: &SyncService, ids: Vec<i64>) -> Result<()> {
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
        let Some(remote) = work.remote_id else {
            continue;
        };
        if work.star == 0 && work.comment.is_empty() && work.progress.is_none() {
            continue;
        }
        let changes = SyncService::review_changes(
            work,
            &[
                crate::service::sync::ReviewField::Star,
                crate::service::sync::ReviewField::Comment,
                crate::service::sync::ReviewField::Progress,
            ],
        );
        match service.push_review(work.id, changes).await {
            Ok(_) => pushed += 1,
            Err(err) => eprintln!("RJ{}: {err}", work.id),
        }
        let _ = remote;
    }
    println!("pushed {pushed} review(s) to the cloud");
    Ok(())
}
