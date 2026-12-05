use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use clap::Args;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};

use crate::cli::context::AppContext;
use crate::domain::id::is_local_source_id;
use crate::service::api::{BrowseParams, Order};
use crate::service::download::Overwrite;
use crate::service::sync_download::{DownloadOptions, Downloader};
use crate::storage::db::TagStrategy;

#[derive(Debug, Args)]
pub struct DlArgs {
    /// Work ids to download; accepts both RJ ids and remote ids.
    #[arg(value_name = "ID")]
    pub ids: Vec<i64>,

    /// Download the newest page of works instead of explicit ids.
    #[arg(long, conflicts_with_all = ["ids", "popular"])]
    pub latest: bool,

    /// Download the current popular works.
    #[arg(long, conflicts_with = "ids")]
    pub popular: bool,

    /// Download the works recommended for this account.
    #[arg(long, conflicts_with = "ids")]
    pub recommend: bool,

    /// Download search results for this keyword.
    #[arg(long, value_name = "QUERY")]
    pub search: Option<String>,

    /// Page to fetch for `--latest`, `--popular`, or `--search`.
    #[arg(long, default_value_t = 1)]
    pub page: u32,

    /// How many works to fetch per page.
    #[arg(long, default_value_t = 20)]
    pub page_size: u32,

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
}

pub async fn run(ctx: &AppContext, args: DlArgs) -> Result<()> {
    let options = DownloadOptions {
        overwrite: if args.overwrite {
            Overwrite::Replace
        } else {
            Overwrite::Skip
        },
        fetch_cover: args.cover || ctx.config.fetch_cover,
        concurrency: args
            .concurrency
            .or(Some(ctx.config.api_max_concurrent_requests as usize))
            .unwrap_or(4)
            .max(1),
        tag_strategy: TagStrategy::parse(&ctx.config.tag_strategy)
            .unwrap_or(TagStrategy::CommonOnly),
        tag_filter: ctx.config.tag_filter.iter().cloned().collect(),
        force: args.force,
    };
    let progress = Arc::new(ProgressBars::new());
    let downloader = Downloader::new(
        ctx.api.clone(),
        ctx.files.clone(),
        ctx.db.clone(),
        options,
        ctx.filters.clone(),
        Some(progress.handle()),
    );

    let targets = resolve_targets(ctx, &args).await?;
    let mut interrupted = false;
    for remote_id in targets {
        let result = tokio::select! {
            result = downloader.download(remote_id) => result,
            _ = tokio::signal::ctrl_c() => {
                interrupted = true;
                break;
            }
        };
        match result {
            Ok(report) => report_line(&report),
            Err(err) => eprintln!("work {remote_id}: {err}"),
        }
    }
    progress.clear();
    if interrupted {
        eprintln!("interrupted: unfinished files stay as `.part` and resume next run");
    }
    Ok(())
}

/// Turn the CLI selection flags into a concrete list of remote ids.
async fn resolve_targets(ctx: &AppContext, args: &DlArgs) -> Result<Vec<i64>> {
    if !args.ids.is_empty() {
        let mut out = Vec::with_capacity(args.ids.len());
        for id in &args.ids {
            out.push(to_remote(ctx, *id).await?);
        }
        return Ok(out);
    }
    let params = BrowseParams::new(args.page, args.page_size, false, Order::CreateDate, false);
    let page = if let Some(query) = &args.search {
        ctx.api.search(query, &params).await?
    } else if args.recommend {
        ctx.api.recommend(args.page).await?
    } else if args.popular {
        ctx.api.popular(args.page).await?
    } else {
        ctx.api.works(&params).await?
    };
    let mut out = Vec::with_capacity(page.works.len());
    for work in &page.works {
        if let Some(id) = work.get("id").and_then(serde_json::Value::as_i64) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Accept either a local RJ id or a remote id.
async fn to_remote(ctx: &AppContext, id: i64) -> Result<i64> {
    if is_local_source_id(id) {
        return Ok(id);
    }
    let db = ctx.db.lock().await;
    Ok(db.local_id_for_remote(id)?.unwrap_or(id))
}

fn report_line(report: &crate::service::sync_download::DownloadReport) {
    let label = report
        .local_id
        .map(|id| format!("RJ{id}"))
        .unwrap_or_else(|| format!("#{}", report.remote_id));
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
