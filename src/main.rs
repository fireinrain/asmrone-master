use std::process::ExitCode;

use anyhow::{Context, Result};
use asmrone_master::cli::{self, Cli, Command};
use clap::{CommandFactory, Parser};
use tracing_subscriber::EnvFilter;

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
    let Some(command) = cli.command else {
        println!("asmrone-master: run `asmrone-master --help` to see available commands");
        return Ok(());
    };

    // Completion and self-management commands must not require a usable config
    // or database, so they are handled before the runtime and context are built.
    // This keeps `self uninstall --all` working even after the data directory
    // has already been removed.
    let command = match command {
        Command::Completion(args) => {
            let mut cmd = Cli::command();
            let name = cmd.get_name().to_string();
            clap_complete::generate(args.shell, &mut cmd, name, &mut std::io::stdout());
            return Ok(());
        }
        Command::SelfCmd(args) => return cli::self_cmd::run(args),
        other => other,
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to start the async runtime")?;

    runtime.block_on(async move {
        let ctx = cli::context::AppContext::load(cli.pretty).await?;
        dispatch(&ctx, command).await
    })
}

async fn dispatch(ctx: &cli::context::AppContext, command: Command) -> Result<()> {
    match command {
        Command::Browse(args) => cli::browse::run(ctx, args).await,
        Command::Dl(args) => cli::dl::run(ctx, args).await,
        Command::Info(args) => cli::info::run(ctx, args).await,
        Command::Library(args) => cli::library::run(ctx, args).await,
        Command::Open(args) => cli::open::run(ctx, args).await,
        Command::Review(args) => cli::review::run(ctx, args).await,
        Command::Pl(args) => cli::pl::run(ctx, args).await,
        Command::Vote(args) => cli::vote::run(ctx, args).await,
        Command::Sync(args) => cli::sync::run(ctx, args).await,
        Command::Player(args) => cli::player::run(ctx, args).await,
        Command::Utils(args) => cli::utils::run(ctx, args).await,
        Command::Config(args) => cli::config::run(ctx, args).await,
        Command::Auth(args) => cli::auth::run(ctx, args).await,
        Command::Doctor(args) => cli::doctor::run(ctx, args).await,
        Command::SelfCmd(_) | Command::Completion(_) => Ok(()),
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
