use anyhow::Result;
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;

/// `asmrone-master auth` — inspect or refresh the asmr.one login session.
#[derive(Debug, Args)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub command: AuthCommand,
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Print the current account and token expiry without exposing the token.
    Status,
    /// Force a fresh login and report the resulting expiry.
    Login,
    /// Drop the cached token so the next request signs in again.
    Logout,
}

pub async fn run(ctx: &AppContext, args: AuthArgs) -> Result<()> {
    match args.command {
        AuthCommand::Status => status(ctx).await,
        AuthCommand::Login => login(ctx).await,
        AuthCommand::Logout => logout(ctx).await,
    }
}

async fn status(ctx: &AppContext) -> Result<()> {
    let session = ctx.api.session().await?;
    println!("account: {}", session.username);
    println!("api:     {}", ctx.api.base_url());
    match session.expires_at {
        Some(expires) => println!("expires: {}", format_expiry(expires)),
        None => println!("expires: unknown"),
    }
    Ok(())
}

async fn login(ctx: &AppContext) -> Result<()> {
    ctx.api.logout().await;
    let session = ctx.api.session().await?;
    println!("signed in as {}", session.username);
    match session.expires_at {
        Some(expires) => println!("token valid until {}", format_expiry(expires)),
        None => println!("token validity unknown"),
    }
    Ok(())
}

async fn logout(ctx: &AppContext) -> Result<()> {
    if ctx.api.logout().await {
        println!("logged out; the cached token was removed");
    } else {
        println!("no cached token to remove");
    }
    Ok(())
}

/// Render a Unix timestamp as a local date and time.
fn format_expiry(timestamp: i64) -> String {
    match chrono::DateTime::from_timestamp(timestamp, 0) {
        Some(utc) => utc
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        None => timestamp.to_string(),
    }
}
