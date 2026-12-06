use anyhow::{Context, Result};
use clap::Args;

use crate::cli::context::AppContext;
use crate::domain::id::source_to_id;
use crate::domain::models::WorkInfo;
use crate::storage::db::StoredWork;

#[derive(Debug, Args)]
pub struct InfoArgs {
    /// Work id to inspect; accepts RJ/VJ/BJ codes and remote ids.
    #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
    pub id: i64,

    /// Show the raw JSON payload instead of a formatted summary.
    #[arg(long)]
    pub json: bool,

    /// Read from the local database only, without any network request.
    #[arg(long)]
    pub local: bool,

    /// Save the fetched metadata into the local database without downloading.
    #[arg(long)]
    pub save: bool,
}

pub async fn run(ctx: &AppContext, args: InfoArgs) -> Result<()> {
    if args.local {
        let db = ctx.db.lock().await;
        let work = db.find_work(args.id)?.with_context(|| {
            format!("work {} is not stored locally", crate::cli::label(args.id))
        })?;
        print_stored(&work);
        return Ok(());
    }

    let remote = {
        let db = ctx.db.lock().await;
        db.find_work(args.id)?
            .and_then(|work| work.remote_id)
            .unwrap_or(args.id)
    };
    let info = ctx.api.work(remote).await.with_context(|| {
        format!(
            "{} could not be fetched from asmr.one",
            crate::cli::label(args.id)
        )
    })?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        print_remote(&info);
    }
    if args.save {
        let strategy = crate::storage::db::TagStrategy::parse(&ctx.config.tag_strategy)
            .unwrap_or(crate::storage::db::TagStrategy::CommonOnly);
        let filter = ctx.config.tag_filter.iter().cloned().collect();
        let outcome = {
            let mut db = ctx.db.lock().await;
            db.upsert_work(&info, strategy, &filter)?
        };
        let local_id = crate::domain::id::source_to_id(&info.source_id).unwrap_or(remote);
        println!(
            "{}: metadata saved locally ({} tag(s) dropped by the strategy)",
            crate::cli::label(local_id),
            outcome.dropped_tags.len()
        );
    }
    Ok(())
}

fn print_remote(info: &WorkInfo) {
    let local = source_to_id(&info.source_id)
        .map(crate::cli::label)
        .unwrap_or_else(|| info.source_id.clone());
    println!("{local}  {}", title_of(info));
    println!("  circle: {}", circle_of(info));
    if let Some(rate) = info.rate_average {
        println!("  rating: {rate:.2}");
    }
    if !info.release.is_empty() {
        println!("  release: {}", info.release);
    }
    println!("  price: {}, downloads: {}", info.price, info.dl_count);
    if info.has_subtitle {
        println!("  subtitles: yes");
    }
    if !info.vas.is_empty() {
        let names: Vec<&str> = info.vas.iter().map(|va| va.name.as_str()).collect();
        println!("  voice actors: {}", names.join(", "));
    }
    if !info.tags.is_empty() {
        let names: Vec<&str> = info.tags.iter().map(|tag| tag.name.as_str()).collect();
        println!("  tags: {}", names.join(", "));
    }
}

fn print_stored(work: &StoredWork) {
    println!("{}  {}", crate::cli::label(work.id), work.title);
    println!("  circle: {}", work.circle_name);
    println!("  rating: {}", work.star);
    if !work.comment.is_empty() {
        println!("  comment: {}", work.comment);
    }
    if let Some(progress) = work.progress {
        println!("  progress: {}", progress.as_str());
    }
    if !work.notes.is_empty() {
        println!("  notes: {}", work.notes);
    }
    println!(
        "  stored: {}, held: {}",
        yes_no(work.stored),
        yes_no(work.held)
    );
}

fn title_of(info: &WorkInfo) -> &str {
    if info.title.is_empty() {
        &info.name
    } else {
        &info.title
    }
}

fn circle_of(info: &WorkInfo) -> &str {
    info.raw
        .get("circle")
        .and_then(|circle| circle.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("-")
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
