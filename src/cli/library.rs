use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use xxhash_rust::xxh3::Xxh3;

use crate::cli::context::AppContext;
use crate::cli::label;
use crate::service::download::{FileDownloader, Overwrite};
use crate::storage::db::StoredWork;
use crate::storage::files::{Location, format_bytes};

/// `asmrone-master library` — everything about works already on disk.
#[derive(Debug, Args)]
pub struct LibraryArgs {
    #[command(subcommand)]
    pub command: LibraryCommand,
}

#[derive(Debug, Subcommand)]
pub enum LibraryCommand {
    /// List works known to the local database, newest first.
    List {
        /// Keyword matched against title, circle, tags, and voice actors.
        #[arg(value_name = "KEYWORD")]
        keyword: Option<String>,
        /// Only list works whose files are stored.
        #[arg(long)]
        stored: bool,
        /// Only list works marked as held.
        #[arg(long)]
        held: bool,
        /// Maximum number of rows to print.
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// Print on-disk sizes alongside each work.
        #[arg(long)]
        size: bool,
    },
    /// Print the resolved path of a work, optionally opening it.
    Which {
        /// Work id to locate.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
        /// Open the containing directory in the file manager.
        #[arg(long)]
        show: bool,
    },
    /// Move downloaded works from the download directory into storage.
    Store {
        /// Work ids to store; accepts RJ/VJ/BJ codes and remote ids.
        #[arg(value_name = "ID", required = true, value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
        /// Replace files that already exist in storage.
        #[arg(long)]
        replace: bool,
    },
    /// Reconcile on-disk works with the database state.
    Check {
        /// Work ids to check; accepts RJ/VJ/BJ codes and remote ids.
        #[arg(value_name = "ID", required = true, value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
    },
    /// Verify stored files against the server's xxh128 digests.
    Verify {
        /// Work ids to verify.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
        /// Skip hashing; only report missing files.
        #[arg(long)]
        offline: bool,
        /// Verify every work in the download directory.
        #[arg(long)]
        all: bool,
    },
    /// Compare local files with the recorded remote file list.
    Diff {
        /// Work id to inspect.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
    },
    /// Re-download files that are missing from a work directory.
    Recover {
        /// Work id to repair.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
        /// Only recover paths matching this regular expression.
        #[arg(long, value_name = "REGEX")]
        regex: Option<String>,
        /// Also restore files that the filename filter excluded.
        #[arg(long)]
        ignore_filter: bool,
    },
    /// Report library size, work counts, and the configured budget.
    Stats,
    /// Find leftover `.part` files and empty directories; delete with `--apply`.
    Prune {
        /// Actually delete what the scan reports.
        #[arg(long)]
        apply: bool,
    },
    /// Mark a work as held and store an optional note.
    Hold {
        /// Work id to hold.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
        /// Reason or note to save with the hold.
        #[arg(short, long, value_name = "TEXT")]
        comment: Option<String>,
        /// Clear the hold flag instead of setting it.
        #[arg(long)]
        clear: bool,
    },
    /// Delete a work from the library: database rows and, with `--files`, disk.
    Remove {
        /// Work ids to delete.
        #[arg(value_name = "ID", required = true, value_parser = crate::cli::work_id)]
        ids: Vec<i64>,
        /// Also delete the work's files from the download and storage directories.
        #[arg(long)]
        files: bool,
        /// Delete files from the storage directory only.
        #[arg(long, conflicts_with = "files")]
        storage_only: bool,
        /// Print what would be deleted without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage symlinks in the configured view directory.
    View {
        #[command(subcommand)]
        command: ViewCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum ViewCommand {
    /// Rebuild one symlink per stored work.
    Refresh,
    /// Remove a single work's symlink.
    Remove {
        /// Work id whose link should be removed.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
    },
}

pub async fn run(ctx: &AppContext, args: LibraryArgs) -> Result<()> {
    match args.command {
        LibraryCommand::List {
            keyword,
            stored,
            held,
            limit,
            size,
        } => list(ctx, keyword.as_deref(), stored, held, limit, size).await,
        LibraryCommand::Which { id, show } => which(ctx, id, show).await,
        LibraryCommand::Store { ids, replace } => store(ctx, ids, replace).await,
        LibraryCommand::Check { ids } => check(ctx, ids).await,
        LibraryCommand::Verify { ids, offline, all } => verify(ctx, ids, offline, all).await,
        LibraryCommand::Diff { id } => diff(ctx, id).await,
        LibraryCommand::Recover {
            id,
            regex,
            ignore_filter,
        } => recover(ctx, id, regex.as_deref(), ignore_filter).await,
        LibraryCommand::Stats => stats(ctx).await,
        LibraryCommand::Prune { apply } => prune(ctx, apply),
        LibraryCommand::Hold { id, comment, clear } => {
            hold(ctx, id, comment.as_deref(), clear).await
        }
        LibraryCommand::Remove {
            ids,
            files,
            storage_only,
            dry_run,
        } => remove(ctx, ids, files, storage_only, dry_run).await,
        LibraryCommand::View { command } => view(ctx, command).await,
    }
}

async fn list(
    ctx: &AppContext,
    keyword: Option<&str>,
    stored: bool,
    held: bool,
    limit: u32,
    show_size: bool,
) -> Result<()> {
    let keyword = keyword.map(str::to_lowercase);
    let works = {
        let db = ctx.db.lock().await;
        if keyword.is_some() {
            // A keyword must be applied before the limit, otherwise a match
            // outside the newest rows would silently disappear. Scan the whole
            // table in that case and stop once enough rows are printed.
            let all = db.list_works(u32::MAX, stored, held)?;
            let mut matched = Vec::new();
            for work in all {
                if matches(&work, keyword.as_deref().unwrap_or_default()) {
                    matched.push(work);
                    if matched.len() >= limit.max(1) as usize {
                        break;
                    }
                }
            }
            matched
        } else {
            db.list_works(limit.max(1), stored, held)?
        }
    };
    let mut printed = 0usize;
    let mut records = Vec::new();
    for work in works {
        let flags = format!(
            "{}{}",
            if work.stored { "S" } else { "-" },
            if work.held { "H" } else { "-" }
        );
        let name = label(work.id);
        if ctx.pretty {
            let mut record = vec![
                name,
                format!("★{}", work.star),
                flags,
                work.title.clone(),
                work.circle_name.clone(),
            ];
            if show_size {
                record.insert(3, format_bytes(work.total_size.max(0) as u64));
            }
            records.push(record);
        } else if show_size {
            println!(
                "{:<10} ★{:<2} {:<3} {:<9} {}  [{}]",
                name,
                work.star,
                flags,
                format_bytes(work.total_size.max(0) as u64),
                work.title,
                work.circle_name
            );
        } else {
            println!(
                "{:<10} ★{:<2} {:<3} {}  [{}]",
                name, work.star, flags, work.title, work.circle_name
            );
        }
        printed += 1;
    }
    if ctx.pretty && !records.is_empty() {
        let headers = if show_size {
            vec!["name", "rating", "flags", "size", "title", "circle"]
        } else {
            vec!["name", "rating", "flags", "title", "circle"]
        };
        let mut aligns = vec![
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Left,
        ];
        if show_size {
            aligns.push(crate::cli::table::Align::Right);
        }
        aligns.push(crate::cli::table::Align::Left);
        aligns.push(crate::cli::table::Align::Left);
        crate::cli::table::print(&headers, &records, &aligns);
    }
    if printed == 0 {
        println!("no matching works");
    } else if printed == limit.max(1) as usize {
        println!("\nshowing the newest {printed} work(s); raise --limit to see more");
    }
    Ok(())
}

/// Match a keyword against the searchable fields of a stored work.
fn matches(work: &StoredWork, keyword: &str) -> bool {
    if work.title.to_lowercase().contains(keyword)
        || work.circle_name.to_lowercase().contains(keyword)
        || work.comment.to_lowercase().contains(keyword)
        || work.notes.to_lowercase().contains(keyword)
    {
        return true;
    }
    if work
        .tags
        .iter()
        .any(|tag| tag.name.to_lowercase().contains(keyword))
    {
        return true;
    }
    work.vas
        .iter()
        .any(|va| va.name.to_lowercase().contains(keyword))
}

async fn which(ctx: &AppContext, id: i64, show: bool) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    let exists = ctx.files.exists(local_id)?;
    let Some(location) = ctx.files.locate(local_id, Location::Storage)? else {
        anyhow::bail!("{} is not present in download or storage", label(local_id));
    };
    let path = ctx.files.work_path(local_id, location)?;
    println!("{} ({})", path.display(), exists.describe());
    if show {
        crate::cli::open::open_path(&path)?;
    }
    Ok(())
}

async fn store(ctx: &AppContext, ids: Vec<i64>, replace: bool) -> Result<()> {
    for id in ids {
        let local_id = ctx.resolve_local(id).await?;
        let name = label(local_id);
        match ctx.files.store(local_id, replace) {
            Ok(0) => println!("{name}: nothing to store"),
            Ok(count) => {
                println!("{name}: stored {count} file(s)");
                {
                    let mut db = ctx.db.lock().await;
                    db.set_stored(local_id, true)?;
                }
                if ctx.files.remove_view_link(local_id).unwrap_or(false) {
                    let _ = ctx.files.refresh_view();
                }
            }
            Err(err) => eprintln!("{name}: {err}"),
        }
    }
    Ok(())
}

/// Reconcile each work between disk and the database.
async fn check(ctx: &AppContext, ids: Vec<i64>) -> Result<()> {
    let mut missing = Vec::new();
    for id in ids {
        let local_id = ctx.resolve_local(id).await.unwrap_or(id);
        let work = {
            let db = ctx.db.lock().await;
            db.find_work(local_id)?
        };
        let Some(work) = work else {
            let name = label(local_id);
            println!("{name}: not in the database; run `asmrone-master dl get {name}`");
            continue;
        };
        let name = label(local_id);
        let exists = ctx.files.exists(local_id)?;
        match (exists.download, exists.storage, work.stored) {
            (false, false, _) => {
                println!("{name}: missing on disk; needs download");
                missing.push(local_id);
            }
            (true, _, true) => {
                let moved = ctx.files.store(local_id, false)?;
                println!("{name}: moved {moved} file(s) into storage");
            }
            (_, true, false) => {
                let mut db = ctx.db.lock().await;
                db.set_stored(local_id, true)?;
                println!("{name}: marked as stored");
            }
            _ => println!("{name}: nothing to update"),
        }
    }
    if !missing.is_empty() {
        let list = missing
            .iter()
            .map(|id| label(*id))
            .collect::<Vec<_>>()
            .join(" ");
        println!("download these with: asmrone-master dl get {list}");
    }
    Ok(())
}

async fn verify(ctx: &AppContext, ids: Vec<i64>, offline: bool, all: bool) -> Result<()> {
    let targets = if all {
        ctx.files.list(Location::Download)?
    } else {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(ctx.resolve_local(id).await?);
        }
        out
    };
    if targets.is_empty() {
        println!("nothing to verify");
        return Ok(());
    }
    let mut failures = Vec::new();
    for local_id in targets {
        if !verify_one(ctx, local_id, offline).await? {
            failures.push(local_id);
        }
    }
    if failures.is_empty() {
        if offline {
            println!("all listed files are present; no hashes were checked (--offline)");
        } else {
            println!("all verified files match the server");
        }
    } else {
        let list = failures
            .iter()
            .map(|id| label(*id))
            .collect::<Vec<_>>()
            .join(" ");
        println!("verification failed for: {list}");
        println!("re-download them with: asmrone-master dl get --force {list}");
    }
    Ok(())
}

/// Verify a single work; returns `true` when every checked file is sound.
async fn verify_one(ctx: &AppContext, local_id: i64, offline: bool) -> Result<bool> {
    let name = label(local_id);
    let records = {
        let db = ctx.db.lock().await;
        db.load_recovery(local_id)?
    };
    let Some(records) = records else {
        println!("{name}: no recovery records; run `asmrone-master dl update {name}`");
        return Ok(false);
    };
    let Some(location) = ctx.files.locate(local_id, Location::Storage)? else {
        println!("{name}: not present on disk");
        return Ok(false);
    };
    let work_dir = ctx.files.work_path(local_id, location)?;

    let mut missing = Vec::new();
    let mut bad = Vec::new();
    let mut checked = 0usize;
    for record in records.iter().filter(|record| record.should_download) {
        let path = work_dir.join(&record.path);
        if !path.is_file() {
            missing.push(record.path.clone());
            continue;
        }
        if offline {
            continue;
        }
        let Some(file_id) = record.file_id else {
            continue;
        };
        let digest = hash_file(&path)?;
        checked += 1;
        if !ctx.api.verify_file_hash(file_id, &digest).await? {
            bad.push(record.path.clone());
        }
    }

    if !missing.is_empty() {
        println!("{name}: {} missing file(s):", missing.len());
        for path in &missing {
            println!("  {path}");
        }
    }
    if !bad.is_empty() {
        println!("{name}: {} file(s) failed hash verification:", bad.len());
        for path in &bad {
            println!("  {path}");
        }
    }
    let ok = missing.is_empty() && bad.is_empty();
    if ok {
        println!("{name}: ok ({checked} file(s) hashed)");
    }
    Ok(ok)
}

/// Stream a file through xxh3-128 and return its lowercase hex digest.
fn hash_file(path: &Path) -> Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hasher = Xxh3::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("cannot read {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:032x}", hasher.digest128()))
}

async fn diff(ctx: &AppContext, id: i64) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    let name = label(local_id);
    let records = {
        let db = ctx.db.lock().await;
        db.load_recovery(local_id)?
    }
    .with_context(|| {
        format!("no recovery records for {name}; run `asmrone-master dl update {name}`")
    })?;

    let local: BTreeSet<PathBuf> = match ctx.files.locate(local_id, Location::Download)? {
        Some(location) => {
            let dir = ctx.files.work_path(local_id, location)?;
            collect_files(&dir)?
        }
        None => BTreeSet::new(),
    };
    let should: BTreeSet<PathBuf> = records
        .iter()
        .filter(|record| record.should_download)
        .map(|record| PathBuf::from(&record.path))
        .collect();
    let filtered: BTreeSet<PathBuf> = records
        .iter()
        .filter(|record| !record.should_download)
        .map(|record| PathBuf::from(&record.path))
        .collect();

    println!("{name}");
    let missing = should.difference(&local).collect::<Vec<_>>();
    if !missing.is_empty() {
        println!("  missing ({}):", missing.len());
        for path in missing {
            println!("    - {}", path.display());
        }
    }
    let extra = local
        .difference(&should)
        .filter(|path| !filtered.contains(*path))
        .collect::<Vec<_>>();
    if !extra.is_empty() {
        println!("  added locally ({}):", extra.len());
        for path in extra {
            println!("    + {}", path.display());
        }
    }
    let filtered_present = filtered.intersection(&local).collect::<Vec<_>>();
    if !filtered_present.is_empty() {
        println!("  filtered but present ({}):", filtered_present.len());
        for path in filtered_present {
            println!("    ~ {}", path.display());
        }
    }
    println!("  {} remote, {} local", should.len(), local.len());
    Ok(())
}

async fn recover(
    ctx: &AppContext,
    id: i64,
    regex: Option<&str>,
    ignore_filter: bool,
) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    let name = label(local_id);
    let records = {
        let db = ctx.db.lock().await;
        db.load_recovery(local_id)?
    }
    .with_context(|| {
        format!("no recovery records for {name}; run `asmrone-master dl update {name}`")
    })?;
    let work_dir = ctx.files.work_path(local_id, Location::Download)?;
    let pattern = regex
        .map(regex::Regex::new)
        .transpose()
        .with_context(|| "invalid --regex pattern")?;

    let mut targets = Vec::new();
    for record in &records {
        if !record.should_download && !ignore_filter {
            continue;
        }
        if let Some(pattern) = &pattern
            && !pattern.is_match(&record.path)
        {
            continue;
        }
        let path = work_dir.join(&record.path);
        if path.is_file() {
            continue;
        }
        targets.push((record.url.clone(), path));
    }
    if targets.is_empty() {
        println!("{name}: nothing to recover");
        return Ok(());
    }

    let downloader = FileDownloader::new(ctx.api.transport_handle(), Overwrite::Skip);
    let mut recovered = 0usize;
    let mut failed = 0usize;
    for (url, path) in targets {
        match downloader.download(&url, &path, None, None).await {
            Ok(_) => recovered += 1,
            Err(err) => {
                failed += 1;
                eprintln!("{}: {err}", path.display());
            }
        }
    }
    println!("{name}: recovered {recovered}, failed {failed}");
    Ok(())
}

async fn stats(ctx: &AppContext) -> Result<()> {
    if ctx.config.max_storage_bytes > 0 {
        crate::service::sync_download::backfill_work_sizes(&ctx.files, &ctx.db).await?;
    }
    let (works, recorded) = {
        let db = ctx.db.lock().await;
        let works = db.list_works(u32::MAX, false, false)?;
        (works, db.total_known_size()? as u64)
    };
    let stored = works.iter().filter(|work| work.stored).count();
    let storage = ctx.files.directory_size(ctx.files.storage_dir())?;
    let download = ctx.files.directory_size(ctx.files.download_dir())?;
    let total = storage.saturating_add(download);

    println!("works:    {} known, {} stored", works.len(), stored);
    println!("storage:  {}", format_bytes(storage));
    println!("download: {}", format_bytes(download));
    println!("total:    {}", format_bytes(total));
    if ctx.config.max_storage_bytes > 0 {
        let budget = ctx.config.max_storage_bytes;
        let percent = (total as f64 / budget as f64) * 100.0;
        println!(
            "budget:   {} of {} ({percent:.1}%)",
            format_bytes(total),
            format_bytes(budget)
        );
    } else {
        println!("budget:   unlimited");
    }
    if recorded != total {
        println!("recorded: {} (database total)", format_bytes(recorded));
    }
    Ok(())
}

fn prune(ctx: &AppContext, apply: bool) -> Result<()> {
    let mut parts = Vec::new();
    let mut empty_dirs = Vec::new();
    for root in [ctx.files.download_dir(), ctx.files.storage_dir()] {
        scan_prunable(root, root, &mut parts, &mut empty_dirs)?;
    }

    if parts.is_empty() && empty_dirs.is_empty() {
        println!("nothing to prune");
        return Ok(());
    }
    for path in &parts {
        println!("part   {}", path.display());
    }
    for path in &empty_dirs {
        println!("empty  {}", path.display());
    }
    if !apply {
        println!("dry run; re-run with `--apply` to delete the entries above");
        return Ok(());
    }
    let mut removed = 0usize;
    for path in &parts {
        if std::fs::remove_file(path).is_ok() {
            removed += 1;
        }
    }
    for path in &empty_dirs {
        if std::fs::remove_dir(path).is_ok() {
            removed += 1;
        }
    }
    println!("removed {removed} entr(ies)");
    Ok(())
}

/// Collect `.part` files and empty leaf directories under `dir`.
fn scan_prunable(
    root: &Path,
    dir: &Path,
    parts: &mut Vec<PathBuf>,
    empty_dirs: &mut Vec<PathBuf>,
) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(|| format!("cannot scan {}", dir.display())),
    };
    let mut has_entry = false;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            scan_prunable(root, &path, parts, empty_dirs)?;
            has_entry = true;
        } else {
            has_entry = true;
            if path.extension().is_some_and(|ext| ext == "part") {
                parts.push(path);
            }
        }
    }
    if !has_entry && dir != root {
        empty_dirs.push(dir.to_path_buf());
    }
    Ok(())
}

async fn hold(ctx: &AppContext, id: i64, comment: Option<&str>, clear: bool) -> Result<()> {
    let local_id = ctx.resolve_local(id).await?;
    let name = label(local_id);
    if clear {
        let was_held = {
            let mut db = ctx.db.lock().await;
            db.clear_held(local_id, comment)?
        };
        if was_held {
            println!("{name}: hold cleared");
        } else {
            println!("{name}: was not held");
        }
        return Ok(());
    }
    let already = {
        let mut db = ctx.db.lock().await;
        db.set_held(local_id, comment)?
    };
    if already {
        println!("{name}: already held");
    } else {
        println!("{name}: held");
    }
    Ok(())
}

/// Delete works from the library.
///
/// Database rows are always removed; `--files` also deletes the work
/// directories, which is the only way to reclaim space from the CLI.
async fn remove(
    ctx: &AppContext,
    ids: Vec<i64>,
    files: bool,
    storage_only: bool,
    dry_run: bool,
) -> Result<()> {
    let mut failures = 0usize;
    for id in ids {
        let local_id = match ctx.resolve_local(id).await {
            Ok(local_id) => local_id,
            Err(err) => {
                eprintln!("{}: {err}", label(id));
                failures += 1;
                continue;
            }
        };
        let name = label(local_id);
        if dry_run {
            let exists = ctx.files.exists(local_id)?;
            println!(
                "{name}: would remove database rows{} ({})",
                if files || storage_only {
                    " and files"
                } else {
                    ""
                },
                exists.describe()
            );
            continue;
        }
        if files || storage_only {
            let locations: &[Location] = if storage_only {
                &[Location::Storage]
            } else {
                &[Location::Download, Location::Storage]
            };
            for location in locations {
                match ctx.files.remove_work(local_id, *location) {
                    Ok(true) => println!("{name}: deleted {} copy", location.as_str()),
                    Ok(false) => {}
                    Err(err) => {
                        eprintln!("{name}: failed to delete {} copy: {err}", location.as_str());
                        failures += 1;
                    }
                }
            }
        }
        let forgotten = {
            let mut db = ctx.db.lock().await;
            db.forget_work(local_id)?
        };
        if forgotten {
            println!("{name}: removed from the database");
        } else {
            println!("{name}: was not in the database");
        }
    }
    if failures > 0 {
        anyhow::bail!("{failures} work(s) could not be fully removed");
    }
    Ok(())
}

async fn view(ctx: &AppContext, command: ViewCommand) -> Result<()> {
    match command {
        ViewCommand::Refresh => match ctx.files.refresh_view()? {
            Some(count) => println!("linked {count} works into the view directory"),
            None => println!("no view directory configured"),
        },
        ViewCommand::Remove { id } => {
            let local_id = ctx.resolve_local(id).await?;
            let name = label(local_id);
            if ctx.files.remove_view_link(local_id)? {
                println!("{name}: view link removed");
            } else {
                println!("{name}: no view link to remove");
            }
        }
    }
    Ok(())
}

/// Recursively list every regular file under `dir`, skipping `.part` leftovers.
fn collect_files(dir: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut out = BTreeSet::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(err).with_context(|| format!("cannot scan {}", current.display()));
            }
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_none_or(|ext| ext != "part") {
                let relative = path.strip_prefix(dir).unwrap_or(&path).to_path_buf();
                out.insert(relative);
            }
        }
    }
    Ok(out)
}
