use std::process::ExitCode;

use anyhow::{Context, Result};
use asmrone_master::cli;
use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "asmrone",
    version,
    about = "A terminal client for asmr.one",
    long_about = "Browse, download, and play ASMR works from asmr.one in your terminal."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Download works by id, search results, latest, or popular.
    Dl(cli::dl::DlArgs),
    /// Show a work's details.
    Info(cli::info::InfoArgs),
    /// Query works already stored in the local database.
    Query(cli::query::QueryArgs),
    /// Set ratings, comments, and listening status.
    Review(cli::review::ReviewArgs),
    /// Manage local and cloud playlists.
    Pl(cli::pl::PlArgs),
    /// Vote on tags or attach tags to a work.
    Vote(cli::vote::VoteArgs),
    /// Push or pull review data to and from the cloud.
    Sync(cli::sync::SyncArgs),
    /// Inspect and reorganise downloaded files.
    File(cli::file::FileArgs),
    /// Enter the interactive player.
    Player(cli::player::PlayerArgs),
    /// Assorted helpers such as cover caching and VTT conversion.
    Utils(cli::utils::UtilsArgs),
    /// View and edit settings such as the proxy and account.
    Config(cli::config::ConfigArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_tracing();

    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            report_error(&err);
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to start the async runtime")?;

    runtime.block_on(async move {
        let Some(command) = cli.command else {
            println!("asmrone: run `asmrone --help` to see available commands");
            return Ok(());
        };
        let ctx = cli::context::AppContext::load().await?;
        dispatch(&ctx, command).await
    })
}

async fn dispatch(ctx: &cli::context::AppContext, command: Command) -> Result<()> {
    match command {
        Command::Dl(args) => cli::dl::run(ctx, args).await,
        Command::Info(args) => cli::info::run(ctx, args).await,
        Command::Query(args) => cli::query::run(ctx, args).await,
        Command::Review(args) => cli::review::run(ctx, args).await,
        Command::Pl(args) => cli::pl::run(ctx, args).await,
        Command::Vote(args) => cli::vote::run(ctx, args).await,
        Command::Sync(args) => cli::sync::run(ctx, args).await,
        Command::File(args) => cli::file::run(ctx, args).await,
        Command::Player(args) => cli::player::run(ctx, args).await,
        Command::Utils(args) => cli::utils::run(ctx, args).await,
        Command::Config(args) => cli::config::run(ctx, args).await,
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init();
}

fn report_error(err: &anyhow::Error) {
    eprintln!("error: {err}");
    let mut chain = err.chain().skip(1).peekable();
    if chain.peek().is_some() {
        for cause in chain {
            eprintln!("  caused by: {cause}");
        }
    }
}
