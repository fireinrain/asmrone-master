//! `asmrone-master browse` — read-only discovery of works on asmr.one.
//!
//! Listing never downloads anything; it prints one row per work so the user
//! can pick ids and feed them to `asmrone-master dl get`.

use anyhow::Result;
use clap::{Args, Subcommand};
use serde_json::Value;

use crate::cli::context::AppContext;
use crate::domain::id::id_to_source_name;
use crate::service::api::{BrowseParams, Order, WorkPage, build_search_query};
use crate::storage::files::format_bytes;

#[derive(Debug, Args)]
pub struct BrowseArgs {
    #[command(subcommand)]
    pub command: BrowseCommand,
}

#[derive(Debug, Subcommand)]
// Clap command enums are parsed once at startup, so the size difference between
// variants costs nothing at runtime; boxing would only complicate the parser.
#[allow(clippy::large_enum_variant)]
pub enum BrowseCommand {
    /// List the newest works.
    Latest {
        #[command(flatten)]
        list: ListArgs,
        /// Only list works that ship subtitles.
        #[arg(long)]
        subtitle: bool,
        /// Sort key; see the candidate list for every accepted value.
        #[arg(long, value_name = "KEY", default_value = "create_date", value_parser = order_parser())]
        sort: Order,
        /// Sort ascending instead of descending.
        #[arg(long)]
        asc: bool,
    },
    /// List the currently popular works.
    Popular {
        #[command(flatten)]
        list: ListArgs,
    },
    /// List the works recommended for this account.
    Rec {
        #[command(flatten)]
        list: ListArgs,
    },
    /// Search with keywords and filters.
    Search {
        /// Keywords to match; prefix a word with `!` to exclude it.
        #[arg(value_name = "KEYWORD")]
        keywords: Vec<String>,
        #[command(flatten)]
        filters: SearchFilters,
        #[command(flatten)]
        list: ListArgs,
        /// Sort key; see the candidate list for every accepted value.
        #[arg(long, value_name = "KEY", default_value = "create_date", value_parser = order_parser())]
        sort: Order,
        /// Sort ascending instead of descending.
        #[arg(long)]
        asc: bool,
    },
}

/// Pagination shared by every listing command.
#[derive(Debug, Clone, Args, Default)]
pub struct ListArgs {
    /// Result page to start from.
    #[arg(long, default_value_t = 1)]
    pub page: u32,
    /// How many works to fetch per request.
    #[arg(long, default_value_t = 20)]
    pub page_size: u32,
    /// Stop after this many works, following pages as needed.
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
}

/// Structured filters understood by the search endpoint.
///
/// These map onto the `$tag:...$` expression the API expects; every field is
/// optional so an empty struct searches by keywords alone.
#[derive(Debug, Clone, Args, Default)]
pub struct SearchFilters {
    /// Require a tag; repeatable.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// Exclude a tag; repeatable.
    #[arg(long = "no-tag", value_name = "TAG")]
    pub no_tags: Vec<String>,
    /// Require a voice actor; repeatable.
    #[arg(long = "va", value_name = "NAME")]
    pub vas: Vec<String>,
    /// Exclude a voice actor; repeatable.
    #[arg(long = "no-va", value_name = "NAME")]
    pub no_vas: Vec<String>,
    /// Require a circle.
    #[arg(long, value_name = "NAME")]
    pub circle: Option<String>,
    /// Exclude a circle; repeatable.
    #[arg(long = "no-circle", value_name = "NAME")]
    pub no_circles: Vec<String>,
    /// Require an age rating such as `all` or `r18`.
    #[arg(long, value_name = "AGE", value_parser = age_parser())]
    pub age: Option<String>,
    /// Exclude an age rating; repeatable.
    #[arg(long = "no-age", value_name = "AGE", value_parser = age_parser())]
    pub no_ages: Vec<String>,
    /// Require a language such as `JPN` or `CHI`.
    #[arg(long, value_name = "LANG", value_parser = lang_parser())]
    pub lang: Option<String>,
    /// Exclude a language; repeatable.
    #[arg(long = "no-lang", value_name = "LANG", value_parser = lang_parser())]
    pub no_langs: Vec<String>,
    /// Minimum rating.
    #[arg(long = "min-rate", value_name = "RATE")]
    pub min_rate: Option<f64>,
    /// Maximum rating.
    #[arg(long = "max-rate", value_name = "RATE")]
    pub max_rate: Option<f64>,
    /// Minimum download count.
    #[arg(long = "min-sell", value_name = "N")]
    pub min_sell: Option<i64>,
    /// Maximum download count.
    #[arg(long = "max-sell", value_name = "N")]
    pub max_sell: Option<i64>,
    /// Minimum price.
    #[arg(long = "min-price", value_name = "N")]
    pub min_price: Option<i64>,
    /// Maximum price.
    #[arg(long = "max-price", value_name = "N")]
    pub max_price: Option<i64>,
    /// Minimum duration such as `10` or `10:00`.
    #[arg(long = "min-duration", value_name = "TIME")]
    pub min_duration: Option<String>,
    /// Maximum duration such as `60` or `60:00`.
    #[arg(long = "max-duration", value_name = "TIME")]
    pub max_duration: Option<String>,
}

impl SearchFilters {
    /// Build the filter expression, using `tagger` for tag qualifiers.
    pub fn to_query(&self, keywords: &[String], tagger: &str) -> Option<String> {
        let text = keyword_text(keywords);
        build_search_query(
            &text,
            tagger,
            &self.tags,
            &self.no_tags,
            &self.vas,
            &self.no_vas,
            self.circle.as_deref(),
            &self.no_circles,
            self.age.as_deref(),
            &self.no_ages,
            self.lang.as_deref(),
            &self.no_langs,
            (self.min_rate, self.max_rate),
            (self.min_sell, self.max_sell),
            (self.min_price, self.max_price),
            (self.min_duration.as_deref(), self.max_duration.as_deref()),
        )
    }
}

/// Join keywords into the free-text part, turning `!word` into an exclusion.
pub fn keyword_text(keywords: &[String]) -> String {
    keywords
        .iter()
        .map(|word| {
            let word = word.trim();
            match word.strip_prefix('!') {
                Some(rest) => format!("-{rest}"),
                None => word.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parse a sort key as accepted by `--sort`.
fn parse_order(raw: &str) -> std::result::Result<Order, String> {
    Order::parse(raw).ok_or_else(|| {
        format!(
            "unknown sort key `{raw}`; try create_date, rating, release, dl_count, price, or random"
        )
    })
}

/// Value parser for `--sort`, carrying every sort key so completion can list
/// them instead of falling back to file paths.
pub fn order_parser() -> clap::builder::ValueParser {
    let candidates = Order::ALL.into_iter().map(|order| {
        clap::builder::PossibleValue::new(order.as_str()).help(match order {
            Order::CreateDate => "newest first",
            Order::Rating => "average rating",
            Order::Release => "release date",
            Order::DlCount => "download count",
            Order::Price => "price",
            Order::RateAverage => "average rating (2 decimals)",
            Order::ReviewCount => "review count",
            Order::Id => "work id",
            Order::Nsfw => "nsfw flag",
            Order::Random => "shuffle",
        })
    });
    crate::cli::choices(candidates, parse_order)
}

/// Value parser for `--age`/`--no-age`.
///
/// The known ratings are suggested but other values still pass through, because
/// asmr.one owns that vocabulary and may add entries without a client update.
fn age_parser() -> clap::builder::ValueParser {
    clap::builder::ValueParser::new(crate::cli::SuggestingParser::new([
        clap::builder::PossibleValue::new("all").help("non-adult works"),
        clap::builder::PossibleValue::new("r18").help("adult works"),
    ]))
}

/// Value parser for `--lang`/`--no-lang`.
fn lang_parser() -> clap::builder::ValueParser {
    clap::builder::ValueParser::new(crate::cli::SuggestingParser::new([
        clap::builder::PossibleValue::new("JPN").help("Japanese"),
        clap::builder::PossibleValue::new("CHI").help("Chinese"),
        clap::builder::PossibleValue::new("ENG").help("English"),
        clap::builder::PossibleValue::new("KOR").help("Korean"),
    ]))
}

/// One printable row describing a work returned by a listing endpoint.
#[derive(Debug, Clone)]
pub struct WorkRow {
    pub remote_id: i64,
    pub name: String,
    pub title: String,
    pub circle: String,
    pub rating: Option<f64>,
    pub dl_count: i64,
    pub release: String,
    pub tags: Vec<String>,
}

impl WorkRow {
    /// A compact one-line description used in progress and result output.
    pub fn brief(&self) -> String {
        let rating = match self.rating {
            Some(rating) => format!(" ★{rating:.2}"),
            None => String::new(),
        };
        if self.circle == "-" {
            format!("{}{rating}", self.title)
        } else {
            format!("{}{rating} [{}]", self.title, self.circle)
        }
    }

    /// Read a row out of the loosely-typed JSON a listing endpoint returns.
    pub fn from_value(value: &Value) -> Option<Self> {
        let remote_id = value.get("id").and_then(Value::as_i64)?;
        let name = value
            .get("source_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .or_else(|| id_to_source_name(remote_id).ok())
            .unwrap_or_else(|| remote_id.to_string());
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.is_empty())
            .or_else(|| value.get("name").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let circle = value
            .get("circle")
            .and_then(|circle| circle.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string();
        let tags = value
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(|tag| tag.get("name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            remote_id,
            name,
            title,
            circle,
            rating: value.get("rate_average_2dp").and_then(Value::as_f64),
            dl_count: value.get("dl_count").and_then(Value::as_i64).unwrap_or(0),
            release: value
                .get("release")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            tags,
        })
    }
}

/// Fetch works across pages until `limit` is reached.
///
/// Without a limit exactly one page is fetched, which keeps `--page` meaningful
/// for interactive paging. With a limit the loop keeps following pages, so
/// `--limit 100 --page-size 20` really returns 100 rows instead of silently
/// truncating the first page.
pub async fn paged<F, Fut>(
    mut fetch: F,
    start_page: u32,
    page_size: u32,
    limit: Option<usize>,
) -> std::result::Result<Vec<Value>, crate::service::error::ServiceError>
where
    F: FnMut(u32) -> Fut,
    Fut: std::future::Future<
            Output = std::result::Result<WorkPage, crate::service::error::ServiceError>,
        >,
{
    let page_size = page_size.max(1);
    let mut page = start_page.max(1);
    let mut out = Vec::new();
    loop {
        let result = fetch(page).await?;
        let got = result.works.len();
        out.extend(result.works);
        if let Some(limit) = limit
            && out.len() >= limit
        {
            out.truncate(limit);
            break;
        }
        if got < page_size as usize || limit.is_none() {
            break;
        }
        page = page.saturating_add(1);
    }
    Ok(out)
}

/// Print one aligned row per work.
pub fn print_rows(rows: &[WorkRow], pretty: bool) {
    if rows.is_empty() {
        println!("no works matched");
        return;
    }
    if pretty {
        print_rows_pretty(rows);
        return;
    }
    for row in rows {
        let rating = match row.rating {
            Some(rating) => format!("★{rating:.2}"),
            None => "★-".to_string(),
        };
        let release = if row.release.is_empty() {
            "-".to_string()
        } else {
            row.release.clone()
        };
        let tags = if row.tags.is_empty() {
            String::new()
        } else {
            format!("  {}", row.tags.join(","))
        };
        println!(
            "{:<10} {:<6} {:>6}  {:<10}  {}  [{}]{}",
            row.name, rating, row.dl_count, release, row.title, row.circle, tags
        );
    }
}

/// Render works as a terminal-width aware table for `--pretty`.
fn print_rows_pretty(rows: &[WorkRow]) {
    let records: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let rating = match row.rating {
                Some(rating) => format!("★{rating:.2}"),
                None => "★-".to_string(),
            };
            let release = if row.release.is_empty() {
                "-".to_string()
            } else {
                row.release.clone()
            };
            vec![
                row.name.clone(),
                rating,
                row.dl_count.to_string(),
                release,
                row.title.clone(),
                row.circle.clone(),
                row.tags.join(","),
            ]
        })
        .collect();
    crate::cli::table::print(
        &["name", "rating", "dl", "release", "title", "circle", "tags"],
        &records,
        &[
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Right,
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Left,
            crate::cli::table::Align::Left,
        ],
    );
}

pub async fn run(ctx: &AppContext, args: BrowseArgs) -> Result<()> {
    match args.command {
        BrowseCommand::Latest {
            list,
            subtitle,
            sort,
            asc,
        } => {
            let works = paged(
                |page| {
                    let params = BrowseParams::new(page, list.page_size, subtitle, sort, asc);
                    let api = ctx.api.clone();
                    async move { api.works(&params).await }
                },
                list.page,
                list.page_size,
                list.limit,
            )
            .await?;
            print_rows(&rows_of(&works), ctx.pretty);
        }
        BrowseCommand::Popular { list } => {
            let works = paged(
                |page| {
                    let api = ctx.api.clone();
                    async move { api.popular(page).await }
                },
                list.page,
                list.page_size,
                list.limit,
            )
            .await?;
            print_rows(&rows_of(&works), ctx.pretty);
        }
        BrowseCommand::Rec { list } => {
            let works = paged(
                |page| {
                    let api = ctx.api.clone();
                    async move { api.recommend(page).await }
                },
                list.page,
                list.page_size,
                list.limit,
            )
            .await?;
            print_rows(&rows_of(&works), ctx.pretty);
        }
        BrowseCommand::Search {
            keywords,
            filters,
            list,
            sort,
            asc,
        } => {
            let query = filters
                .to_query(&keywords, &ctx.config.default_tagger)
                .unwrap_or_default();
            if query.is_empty() {
                anyhow::bail!("nothing to search for; pass keywords or at least one filter");
            }
            let works = paged(
                |page| {
                    let params = BrowseParams::new(page, list.page_size, false, sort, asc);
                    let api = ctx.api.clone();
                    let query = query.clone();
                    async move { api.search(&query, &params).await }
                },
                list.page,
                list.page_size,
                list.limit,
            )
            .await?;
            print_rows(&rows_of(&works), ctx.pretty);
        }
    }
    Ok(())
}

fn rows_of(works: &[Value]) -> Vec<WorkRow> {
    works.iter().filter_map(WorkRow::from_value).collect()
}

/// Render a work's file count and total size, used by `--size` listings.
pub fn size_label(files: usize, bytes: u64, unknown: bool) -> String {
    let suffix = if unknown { "+" } else { "" };
    format!("{files} files, {}{suffix}", format_bytes(bytes))
}
