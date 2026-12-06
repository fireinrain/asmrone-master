use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;

#[derive(Debug, Args)]
pub struct VoteArgs {
    #[command(subcommand)]
    pub command: VoteCommand,
}

#[derive(Debug, Subcommand)]
pub enum VoteCommand {
    /// List all tags known to the server.
    List {
        /// Only print tags whose name matches this substring.
        #[arg(long, value_name = "TEXT")]
        filter: Option<String>,
    },
    /// Up- or down-vote a tag on a work.
    Cast {
        /// Work id to vote on.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
        /// Tag id or exact tag name.
        #[arg(value_name = "TAG")]
        tag: String,
        /// Vote the tag down instead of up.
        #[arg(long)]
        down: bool,
    },
    /// Attach one or more tags to a work.
    Attach {
        /// Work id to attach tags to.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
        /// Tag ids or exact names, comma separated.
        #[arg(value_name = "TAG", value_delimiter = ',', required = true)]
        tags: Vec<String>,
    },
    /// Show the tags currently attached to a work.
    Show {
        /// Work id to inspect.
        #[arg(value_name = "ID", value_parser = crate::cli::work_id)]
        id: i64,
        /// Only print tags whose name matches this substring.
        #[arg(long, value_name = "TEXT")]
        filter: Option<String>,
    },
}

pub async fn run(ctx: &AppContext, args: VoteArgs) -> Result<()> {
    match args.command {
        VoteCommand::List { filter } => list(ctx, filter.as_deref()).await,
        VoteCommand::Cast { id, tag, down } => cast(ctx, id, tag, down).await,
        VoteCommand::Attach { id, tags } => attach(ctx, id, tags).await,
        VoteCommand::Show { id, filter } => show(ctx, id, filter.as_deref()).await,
    }
}

/// Resolve a tag given either a numeric id or an exact name.
///
/// Names are looked up against the full tag catalogue, which is the same list
/// `asmrone-master vote list` prints, so users never have to copy ids by hand.
async fn resolve_tag(ctx: &AppContext, tag: &str) -> Result<i64> {
    if let Ok(id) = tag.trim().parse::<i64>() {
        return Ok(id);
    }
    let wanted = tag.trim().to_lowercase();
    if wanted.is_empty() {
        anyhow::bail!("tag cannot be empty");
    }
    let tags = ctx.api.all_tags().await?;
    let mut exact = Vec::new();
    let mut partial = Vec::new();
    if let Some(entries) = tags.as_array() {
        for entry in entries {
            let Some(id) = entry.get("id").and_then(serde_json::Value::as_i64) else {
                continue;
            };
            let name = entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if name.to_lowercase() == wanted {
                exact.push((id, name.to_string()));
            } else if name.to_lowercase().contains(&wanted) {
                partial.push((id, name.to_string()));
            }
        }
    }
    match exact.len() {
        1 => Ok(exact[0].0),
        0 if partial.len() == 1 => Ok(partial[0].0),
        0 if partial.is_empty() => anyhow::bail!("no tag named `{tag}`"),
        _ => {
            let mut candidates = if exact.is_empty() { partial } else { exact };
            candidates.truncate(8);
            let list = candidates
                .iter()
                .map(|(id, name)| format!("{id} {name}"))
                .collect::<Vec<_>>()
                .join("\n  ");
            anyhow::bail!("tag `{tag}` is ambiguous; pick one of:\n  {list}")
        }
    }
}

async fn list(ctx: &AppContext, filter: Option<&str>) -> Result<()> {
    let tags = ctx.api.all_tags().await?;
    let keyword = filter.map(str::to_lowercase);
    let mut printed = 0usize;
    let mut records = Vec::new();
    if let Some(entries) = tags.as_array() {
        for entry in entries {
            let Some(id) = entry.get("id").and_then(serde_json::Value::as_i64) else {
                continue;
            };
            let name = entry
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("-");
            if let Some(keyword) = &keyword
                && !name.to_lowercase().contains(keyword)
            {
                continue;
            }
            if ctx.pretty {
                records.push(vec![id.to_string(), name.to_string()]);
            } else {
                println!("{id:>6}  {name}");
            }
            printed += 1;
        }
    }
    if printed == 0 {
        println!("no tags matched");
    } else if ctx.pretty {
        crate::cli::table::print(
            &["id", "name"],
            &records,
            &[
                crate::cli::table::Align::Right,
                crate::cli::table::Align::Left,
            ],
        );
    }
    Ok(())
}

async fn cast(ctx: &AppContext, id: i64, tag: String, down: bool) -> Result<()> {
    let tag_id = resolve_tag(ctx, &tag).await?;
    let remote = crate::cli::dl::remote_id_for(ctx, id).await?;
    ctx.api
        .vote_tag(tag_id, remote, !down)
        .await
        .map_err(guest_hint)?;
    println!(
        "{}: tag {tag_id} voted {}",
        crate::cli::label(id),
        if down { "down" } else { "up" }
    );
    Ok(())
}

async fn attach(ctx: &AppContext, id: i64, tags: Vec<String>) -> Result<()> {
    if tags.is_empty() {
        anyhow::bail!("no tags supplied");
    }
    let mut tag_ids = Vec::with_capacity(tags.len());
    for tag in &tags {
        tag_ids.push(resolve_tag(ctx, tag).await?);
    }
    let remote = crate::cli::dl::remote_id_for(ctx, id).await?;
    ctx.api
        .attach_tags(&tag_ids, remote)
        .await
        .with_context(|| format!("cannot attach tags to work {}", crate::cli::label(remote)))
        .map_err(guest_hint)?;
    println!(
        "{}: attached {} tag(s)",
        crate::cli::label(remote),
        tag_ids.len()
    );
    Ok(())
}

async fn show(ctx: &AppContext, id: i64, filter: Option<&str>) -> Result<()> {
    let remote = crate::cli::dl::remote_id_for(ctx, id).await?;
    let info = ctx.api.work(remote).await?;
    let keyword = filter.map(str::to_lowercase);
    if info.tags.is_empty() {
        println!("{}: no tags", crate::cli::label(remote));
        return Ok(());
    }
    let mut printed = 0usize;
    let mut records = Vec::new();
    for tag in &info.tags {
        if let Some(keyword) = &keyword
            && !tag.name.to_lowercase().contains(keyword)
        {
            continue;
        }
        let my_vote = match tag.my_vote {
            1 => " ▲",
            -1 => " ▼",
            _ => "",
        };
        if ctx.pretty {
            records.push(vec![
                tag.id.to_string(),
                tag.name.clone(),
                format!("{}{my_vote}", tag.rank()),
            ]);
        } else {
            println!("{:>6}  {:<24} {:>5}{my_vote}", tag.id, tag.name, tag.rank());
        }
        printed += 1;
    }
    if printed == 0 {
        println!("no tags matched");
    } else if ctx.pretty {
        crate::cli::table::print(
            &["id", "name", "rank"],
            &records,
            &[
                crate::cli::table::Align::Right,
                crate::cli::table::Align::Left,
                crate::cli::table::Align::Right,
            ],
        );
    }
    Ok(())
}

/// Turn the server's guest-permission rejection into an actionable hint.
///
/// Accepts any error type so it works on both raw `ServiceError` results and
/// `anyhow` results that already carry context; the whole cause chain is
/// inspected because the server message may sit below a context wrapper.
fn guest_hint<E>(err: E) -> anyhow::Error
where
    E: Into<anyhow::Error>,
{
    let err = err.into();
    let mentions_guest =
        std::iter::successors(Some(err.as_ref() as &dyn std::error::Error), |e| e.source())
            .any(|cause| cause.to_string().contains("guestCanNotVote"));
    if mentions_guest {
        anyhow::anyhow!(
            "asmr.one does not allow the guest account to vote or attach tags; \
             sign in with a real account via `asmrone-master config account <user> <password>`"
        )
    } else {
        err
    }
}
