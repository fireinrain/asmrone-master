use anyhow::Result;
use clap::Args;

use crate::cli::context::AppContext;

#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Keyword matched against title, circle, tags, and voice actors.
    #[arg(value_name = "KEYWORD")]
    pub keyword: Option<String>,

    /// Only list works whose files are stored.
    #[arg(long)]
    pub stored: bool,

    /// Only list works marked as held.
    #[arg(long)]
    pub held: bool,

    /// Maximum number of rows to print.
    #[arg(long, default_value_t = 50)]
    pub limit: u32,
}

pub async fn run(ctx: &AppContext, args: QueryArgs) -> Result<()> {
    let db = ctx.db.lock().await;
    let works = db.list_works(args.limit, args.stored, args.held)?;
    let keyword = args.keyword.as_deref().map(str::to_lowercase);
    let mut printed = 0usize;
    for work in works {
        if let Some(keyword) = &keyword
            && !matches(&work, keyword)
        {
            continue;
        }
        println!(
            "RJ{:<7} ★{:<2} {}  [{}]",
            work.id, work.star, work.title, work.circle_name
        );
        printed += 1;
    }
    if printed == 0 {
        println!("no matching works");
    }
    Ok(())
}

/// Match a keyword against the searchable fields of a stored work.
fn matches(work: &crate::storage::db::StoredWork, keyword: &str) -> bool {
    if work.title.to_lowercase().contains(keyword)
        || work.circle_name.to_lowercase().contains(keyword)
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
