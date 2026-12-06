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
        #[arg(value_name = "ID")]
        id: i64,
        /// Numeric tag id to vote on.
        #[arg(value_name = "TAG_ID")]
        tag_id: i64,
        /// Vote the tag down instead of up.
        #[arg(long)]
        down: bool,
    },
    /// Attach one or more tags to a work.
    Attach {
        /// Work id to attach tags to.
        #[arg(value_name = "ID")]
        id: i64,
        /// Numeric tag ids, comma separated.
        #[arg(value_name = "TAG_IDS", value_delimiter = ',')]
        tag_ids: Vec<i64>,
    },
}

pub async fn run(ctx: &AppContext, args: VoteArgs) -> Result<()> {
    match args.command {
        VoteCommand::List { filter } => list(ctx, filter.as_deref()).await,
        VoteCommand::Cast { id, tag_id, down } => cast(ctx, id, tag_id, down).await,
        VoteCommand::Attach { id, tag_ids } => attach(ctx, id, tag_ids).await,
    }
}

async fn list(ctx: &AppContext, filter: Option<&str>) -> Result<()> {
    let tags = ctx.api.all_tags().await?;
    let keyword = filter.map(str::to_lowercase);
    let mut printed = 0usize;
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
            println!("{id:>6}  {name}");
            printed += 1;
        }
    }
    if printed == 0 {
        println!("no tags matched");
    }
    Ok(())
}

async fn cast(ctx: &AppContext, id: i64, tag_id: i64, down: bool) -> Result<()> {
    let remote = crate::cli::dl::remote_id_for(ctx, id).await?;
    ctx.api
        .vote_tag(tag_id, remote, !down)
        .await
        .map_err(guest_hint)?;
    println!(
        "RJ{}: tag {tag_id} voted {}",
        crate::domain::id::source_to_id(&format!("RJ{id}")).unwrap_or(id),
        if down { "down" } else { "up" }
    );
    Ok(())
}

async fn attach(ctx: &AppContext, id: i64, tag_ids: Vec<i64>) -> Result<()> {
    if tag_ids.is_empty() {
        anyhow::bail!("no tag ids supplied");
    }
    let remote = crate::cli::dl::remote_id_for(ctx, id).await?;
    ctx.api
        .attach_tags(&tag_ids, remote)
        .await
        .with_context(|| format!("cannot attach tags to work {remote}"))
        .map_err(guest_hint)?;
    println!("work {remote}: attached {} tag(s)", tag_ids.len());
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
             sign in with a real account via `asmrone config account <user> <password>`"
        )
    } else {
        err
    }
}
