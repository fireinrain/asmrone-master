use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};

use crate::cli::context::AppContext;
use crate::domain::id::is_local_source_id;
use crate::service::api::{BrowseParams, Order};
use crate::service::download::Overwrite;
use crate::service::sync_download::{DownloadOptions, DownloadReport, Downloader};
use crate::storage::db::TagStrategy;
use crate::storage::files::format_bytes;

/// `asmrone dl` — download works from asmr.one.
#[derive(Debug, Args)]
pub struct DlArgs {
    #[command(subcommand)]
    pub command: DlCommand,
}

#[derive(Debug, Subcommand)]
// Clap command enums are parsed once at startup, so the size difference between
// variants costs nothing at runtime; boxing would only complicate the parser.
#[allow(clippy::large_enum_variant)]
pub enum DlCommand {
    /// Download works by RJ/VJ/BJ id.
    Get {
        /// Work ids to download; accepts RJ/VJ/BJ codes and remote ids.
        #[arg(value_name = "ID", required = true, value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
        #[command(flatten)]
        options: DownloadArgs,
    },
    /// Search asmr.one and download the matching works.
    Search {
        /// Keywords to search for; prefix a word with `!` to exclude it.
        #[arg(value_name = "KEYWORD")]
        keywords: Vec<String>,
        #[command(flatten)]
        filters: crate::cli::browse::SearchFilters,
        /// Result page to start from.
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// How many works to fetch per request.
        #[arg(long, default_value_t = 20)]
        page_size: u32,
        /// Only download the first N matches, following pages as needed.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        /// Sort key: create_date, rating, release, dl_count, price, random.
        #[arg(long, value_name = "KEY", default_value = "create_date", value_parser = crate::cli::browse::parse_order_public)]
        sort: Order,
        /// Sort ascending instead of descending.
        #[arg(long)]
        asc: bool,
        #[command(flatten)]
        options: DownloadArgs,
    },
    /// Download the newest works.
    Latest {
        /// Result page to start from.
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// How many works to fetch per request.
        #[arg(long, default_value_t = 20)]
        page_size: u32,
        /// Only download the first N works, following pages as needed.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        /// Only pick works that ship subtitles.
        #[arg(long)]
        subtitle: bool,
        /// Sort key: create_date, rating, release, dl_count, price, random.
        #[arg(long, value_name = "KEY", default_value = "create_date", value_parser = crate::cli::browse::parse_order_public)]
        sort: Order,
        /// Sort ascending instead of descending.
        #[arg(long)]
        asc: bool,
        #[command(flatten)]
        options: DownloadArgs,
    },
    /// Download the currently popular works.
    Popular {
        /// Result page to start from.
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// How many works to fetch per request.
        #[arg(long, default_value_t = 20)]
        page_size: u32,
        /// Only download the first N works, following pages as needed.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        #[command(flatten)]
        options: DownloadArgs,
    },
    /// Download the works recommended for this account.
    Rec {
        /// Result page to start from.
        #[arg(long, default_value_t = 1)]
        page: u32,
        /// How many works to fetch per request.
        #[arg(long, default_value_t = 20)]
        page_size: u32,
        /// Only download the first N works, following pages as needed.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        #[command(flatten)]
        options: DownloadArgs,
    },
    /// Refresh metadata and recovery records without downloading files.
    Update {
        /// Work ids to refresh.
        #[arg(value_name = "ID", required = true, value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
    },
}

/// Download policy flags shared by every downloading subcommand.
#[derive(Debug, Clone, Args, Default)]
pub struct DownloadArgs {
    /// Replace files that already exist on disk.
    #[arg(long)]
    pub overwrite: bool,
    /// Re-download even when the work is already stored.
    #[arg(long)]
    pub force: bool,
    /// Also download the cover image.
    #[arg(long)]
    pub cover: bool,
    /// Number of parallel file downloads.
    #[arg(long)]
    pub concurrency: Option<usize>,
    /// Report what would be downloaded and the storage impact, then stop.
    ///
    /// No bytes are written to disk. A work whose file sizes are already
    /// recorded locally is measured without fetching its listing again.
    #[arg(long)]
    pub dry_run: bool,
}

pub async fn run(ctx: &AppContext, args: DlArgs) -> Result<()> {
    match args.command {
        DlCommand::Get { ids, options } => {
            let mut targets = Vec::with_capacity(ids.len());
            for id in ids {
                targets.push(Target {
                    remote_id: to_remote(ctx, id).await?,
                    label: None,
                });
            }
            run_queue(ctx, &options, targets).await
        }
        DlCommand::Search {
            keywords,
            filters,
            page,
            page_size,
            limit,
            sort,
            asc,
            options,
        } => {
            let query = filters
                .to_query(&keywords, &ctx.config.default_tagger)
                .unwrap_or_default();
            if query.is_empty() {
                anyhow::bail!("nothing to search for; pass keywords or at least one filter");
            }
            let works = crate::cli::browse::paged(
                |page| {
                    let params = BrowseParams::new(page, page_size, false, sort, asc);
                    let api = ctx.api.clone();
                    let query = query.clone();
                    async move { api.search(&query, &params).await }
                },
                page,
                page_size,
                limit,
            )
            .await?;
            run_queue(ctx, &options, collect_targets(works)).await
        }
        DlCommand::Latest {
            page,
            page_size,
            limit,
            subtitle,
            sort,
            asc,
            options,
        } => {
            let works = crate::cli::browse::paged(
                |page| {
                    let params = BrowseParams::new(page, page_size, subtitle, sort, asc);
                    let api = ctx.api.clone();
                    async move { api.works(&params).await }
                },
                page,
                page_size,
                limit,
            )
            .await?;
            run_queue(ctx, &options, collect_targets(works)).await
        }
        DlCommand::Popular {
            page,
            page_size,
            limit,
            options,
        } => {
            let works = crate::cli::browse::paged(
                |page| {
                    let api = ctx.api.clone();
                    async move { api.popular(page).await }
                },
                page,
                page_size,
                limit,
            )
            .await?;
            run_queue(ctx, &options, collect_targets(works)).await
        }
        DlCommand::Rec {
            page,
            page_size,
            limit,
            options,
        } => {
            let works = crate::cli::browse::paged(
                |page| {
                    let api = ctx.api.clone();
                    async move { api.recommend(page).await }
                },
                page,
                page_size,
                limit,
            )
            .await?;
            run_queue(ctx, &options, collect_targets(works)).await
        }
        DlCommand::Update { ids } => update(ctx, ids).await,
    }
}

/// One queued work: the remote id plus a human label from the listing that
/// produced it, so progress lines can show a title instead of a bare number.
#[derive(Debug, Clone)]
pub struct Target {
    pub remote_id: i64,
    pub label: Option<String>,
}

impl Target {
    /// A short `RJxxxx  title [circle]` description when a listing provided one.
    fn describe(&self, fallback: &str) -> String {
        match &self.label {
            Some(label) if !label.is_empty() => format!("{fallback}  {label}"),
            _ => fallback.to_string(),
        }
    }
}

/// Refresh metadata and recovery records for each id, downloading nothing.
async fn update(ctx: &AppContext, ids: Vec<i64>) -> Result<()> {
    let options = DownloadOptions {
        tag_strategy: TagStrategy::parse(&ctx.config.tag_strategy)
            .unwrap_or(TagStrategy::CommonOnly),
        tag_filter: ctx.config.tag_filter.iter().cloned().collect(),
        ..DownloadOptions::default()
    };
    let downloader = Downloader::new(
        ctx.api.clone(),
        ctx.files.clone(),
        ctx.db.clone(),
        options,
        ctx.filters.clone(),
        None,
    );
    for id in ids {
        let remote_id = to_remote(ctx, id).await?;
        match downloader.refresh(remote_id).await {
            Ok(files) => println!(
                "{}: refreshed metadata and {} recovery record(s)",
                crate::cli::label(remote_id),
                files.len()
            ),
            Err(err) => eprintln!("{}: {err}", crate::cli::label(remote_id)),
        }
    }
    Ok(())
}

/// Build the download options shared by every queue-driven subcommand.
fn build_options(ctx: &AppContext, args: &DownloadArgs) -> DownloadOptions {
    DownloadOptions {
        overwrite: if args.overwrite {
            Overwrite::Replace
        } else {
            Overwrite::Skip
        },
        fetch_cover: args.cover || ctx.config.fetch_cover,
        concurrency: args
            .concurrency
            .or(Some(ctx.config.download_concurrency as usize))
            .unwrap_or(4)
            .max(1),
        tag_strategy: TagStrategy::parse(&ctx.config.tag_strategy)
            .unwrap_or(TagStrategy::CommonOnly),
        tag_filter: ctx.config.tag_filter.iter().cloned().collect(),
        force: args.force,
        max_storage_bytes: ctx.config.max_storage_bytes,
    }
}

/// Preview a download queue without transferring any file bytes.
///
/// Only metadata and file listings are fetched, so this is safe to run on a
/// large queue: it reports per-work sizes, skip reasons and whether the whole
/// batch fits the configured storage budget.
async fn run_estimate(ctx: &AppContext, args: &DownloadArgs, targets: Vec<Target>) -> Result<()> {
    let downloader = Downloader::new(
        ctx.api.clone(),
        ctx.files.clone(),
        ctx.db.clone(),
        build_options(ctx, args),
        ctx.filters.clone(),
        None,
    );

    let mut total_bytes = 0u64;
    let mut total_files = 0usize;
    let mut planned = 0usize;
    let mut blocked_bytes = 0u64;
    let mut blocked = 0usize;
    let mut unknown = false;

    crate::service::sync_download::backfill_work_sizes(&ctx.files, &ctx.db).await?;

    for target in targets {
        let remote_id = target.remote_id;
        match downloader.estimate(remote_id).await {
            Ok(estimate) => {
                let fallback = estimate
                    .local_id
                    .map(crate::cli::label)
                    .unwrap_or_else(|| format!("#{remote_id}"));
                let label = target.describe(&fallback);
                if let Some(reason) = &estimate.skip_reason {
                    // A work rejected purely by the budget still has a known
                    // size; keep it so the final verdict can show the shortfall
                    // instead of reporting an empty queue.
                    if reason.starts_with("storage budget exceeded") && estimate.bytes > 0 {
                        blocked += 1;
                        blocked_bytes = blocked_bytes.saturating_add(estimate.bytes);
                        unknown |= estimate.size_unknown;
                        println!(
                            "{label}: would need {} for {} file(s), but {reason}",
                            format_bytes(estimate.bytes),
                            estimate.files
                        );
                    } else {
                        println!("{label}: skipped ({reason})");
                    }
                    continue;
                }
                planned += 1;
                total_bytes = total_bytes.saturating_add(estimate.bytes);
                total_files += estimate.files;
                unknown |= estimate.size_unknown;
                let suffix = if estimate.size_unknown {
                    " (some sizes unknown)"
                } else {
                    ""
                };
                println!(
                    "{label}: {} file(s), {}{suffix}",
                    estimate.files,
                    format_bytes(estimate.bytes)
                );
            }
            Err(err) => eprintln!("{}: {err}", crate::cli::label(remote_id)),
        }
    }

    println!(
        "\nwould download {total_files} file(s) from {planned} work(s), {} in total{}",
        format_bytes(total_bytes),
        if unknown { " (lower bound)" } else { "" }
    );
    if blocked > 0 {
        println!(
            "{blocked} work(s) blocked by the storage budget, needing {}",
            format_bytes(blocked_bytes)
        );
    }

    let budget = ctx.config.max_storage_bytes;
    if budget == 0 {
        println!("storage budget: unlimited");
    } else if blocked > 0 {
        println!(
            "storage budget: {} — the {} work(s) above would need {}",
            format_bytes(budget),
            blocked,
            format_bytes(blocked_bytes)
        );
    } else if total_bytes == 0 && unknown {
        println!(
            "storage budget: {} available; total size unknown until download starts",
            format_bytes(budget)
        );
    } else {
        let used = {
            let db = ctx.db.lock().await;
            db.total_known_size()?.max(0) as u64
        };
        let projected = used.saturating_add(total_bytes);
        if projected <= budget {
            println!(
                "storage budget: {} of {} used, {} free after this batch",
                format_bytes(projected),
                format_bytes(budget),
                format_bytes(budget - projected)
            );
        } else {
            println!(
                "storage budget: WOULD EXCEED — {} of {} used, this batch needs {}",
                format_bytes(used),
                format_bytes(budget),
                format_bytes(total_bytes)
            );
        }
    }
    println!("dry run: nothing was downloaded");
    Ok(())
}

/// Download a queue of remote ids with live progress, handling Ctrl-C.
async fn run_queue(ctx: &AppContext, args: &DownloadArgs, targets: Vec<Target>) -> Result<()> {
    if targets.is_empty() {
        println!("nothing to download");
        return Ok(());
    }
    if args.dry_run {
        return run_estimate(ctx, args, targets).await;
    }
    let progress = Arc::new(ProgressBars::new());
    let downloader = Downloader::new(
        ctx.api.clone(),
        ctx.files.clone(),
        ctx.db.clone(),
        build_options(ctx, args),
        ctx.filters.clone(),
        Some(progress.handle()),
    );

    let mut interrupted = false;
    for target in targets {
        let remote_id = target.remote_id;
        let result = tokio::select! {
            result = downloader.download(remote_id) => result,
            _ = tokio::signal::ctrl_c() => {
                interrupted = true;
                break;
            }
        };
        match result {
            Ok(report) => report_line(&report, &target),
            Err(err) => eprintln!("{}: {err}", crate::cli::label(remote_id)),
        }
    }
    progress.clear();
    if interrupted {
        eprintln!("interrupted: unfinished files stay as `.part` and resume next run");
    }
    Ok(())
}

/// Turn listing rows into queue entries, keeping a title for each.
fn collect_targets(works: Vec<serde_json::Value>) -> Vec<Target> {
    works
        .iter()
        .filter_map(|work| {
            let row = crate::cli::browse::WorkRow::from_value(work)?;
            Some(Target {
                remote_id: row.remote_id,
                label: Some(row.brief()),
            })
        })
        .collect()
}

/// Accept either a local RJ id or a remote id and return the remote id.
async fn to_remote(ctx: &AppContext, id: i64) -> Result<i64> {
    if is_local_source_id(id) {
        return Ok(id);
    }
    let db = ctx.db.lock().await;
    Ok(db.local_id_for_remote(id)?.unwrap_or(id))
}

fn report_line(report: &DownloadReport, target: &Target) {
    let fallback = report
        .local_id
        .map(crate::cli::label)
        .unwrap_or_else(|| format!("#{}", report.remote_id));
    let label = target.describe(&fallback);
    match (&report.skipped_reason, report.is_ok()) {
        (Some(reason), _) => println!("{label}: skipped ({reason})"),
        (None, true) => println!(
            "{label}: {} downloaded, {} skipped",
            report.downloaded, report.skipped
        ),
        (None, false) => {
            println!(
                "{label}: {} downloaded, {} failed",
                report.downloaded,
                report.failed.len()
            );
            for failure in &report.failed {
                eprintln!("  {failure}");
            }
        }
    }
}

/// Live per-file progress bars sharing one terminal region.
///
/// Bars appear on the first byte so skipped files never flash an empty bar,
/// and they disappear once finished to keep long queues readable.
struct ProgressBars {
    multi: MultiProgress,
    bars: Mutex<HashMap<String, ProgressBar>>,
}

impl ProgressBars {
    fn new() -> Self {
        Self {
            multi: MultiProgress::new(),
            bars: Mutex::new(HashMap::new()),
        }
    }

    /// Build a callback that owns no state beyond this reporter's lifetime.
    fn handle(self: &Arc<Self>) -> crate::service::download::ProgressFn {
        let reporter = Arc::clone(self);
        Arc::new(
            move |path: &std::path::Path, bytes: u64, total: Option<u64>| {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                let mut guard = reporter.bars.lock().expect("progress map");
                let bar = guard.entry(name.clone()).or_insert_with(|| {
                    let template = match total {
                        Some(_) => {
                            "{spinner:.cyan} {msg:<28} [{bar:24}] {percent:>3}% {bytes}/{total_bytes}"
                        }
                        None => "{spinner:.cyan} {msg:<28} [{bar:24}] {bytes}",
                    };
                    let bar = reporter
                        .multi
                        .add(ProgressBar::new(total.unwrap_or(0)))
                        .with_style(
                            ProgressStyle::with_template(template)
                                .expect("progress template")
                                .progress_chars("=> "),
                        )
                        .with_message(name.clone());
                    bar.enable_steady_tick(std::time::Duration::from_millis(120));
                    bar
                });
                if let Some(total) = total {
                    bar.set_length(total);
                }
                let length = bar.length().unwrap_or(u64::MAX);
                bar.set_position(bytes.min(length));
                if total.is_some() && bytes >= length {
                    bar.finish_and_clear();
                }
            },
        )
    }

    /// Drop every bar so the summary prints on a clean screen.
    fn clear(&self) {
        for (_, bar) in self.bars.lock().expect("progress map").drain() {
            bar.finish_and_clear();
        }
        let _ = self.multi.clear();
    }
}

/// Shared helper: resolve a work id for commands that need remote metadata.
pub async fn remote_id_for(ctx: &AppContext, id: i64) -> Result<i64> {
    if !is_local_source_id(id) {
        return Ok(id);
    }
    let db = ctx.db.lock().await;
    if let Some(remote) = db.remote_id_for_local(id)? {
        return Ok(remote);
    }
    drop(db);
    anyhow::Ok(id).context("local work has no remote id yet")
}
