use anyhow::Result;
use clap::Args;
use std::time::Duration;

use crate::cli::context::AppContext;
use crate::service::api::{BrowseParams, Order};
use crate::storage::db::SCHEMA_VERSION;
use crate::storage::files::format_bytes;

/// `asmrone-master doctor` — verify the environment, config, database, and network.
#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Skip the network reachability check.
    #[arg(long)]
    pub offline: bool,
}

pub async fn run(ctx: &AppContext, args: DoctorArgs) -> Result<()> {
    let mut failures = 0usize;

    println!("asmrone-master {}", env!("CARGO_PKG_VERSION"));
    println!();

    report(
        "root directory",
        ctx.paths.root().is_dir(),
        &ctx.paths.root().display().to_string(),
    );
    report(
        "config file",
        ctx.paths.config_file().is_file(),
        &ctx.paths.config_file().display().to_string(),
    );
    report(
        "database",
        ctx.paths.database_file().is_file(),
        &format!(
            "{} (schema v{SCHEMA_VERSION})",
            ctx.paths.database_file().display()
        ),
    );
    report(
        "download dir",
        ctx.files.download_dir().is_dir(),
        &ctx.files.download_dir().display().to_string(),
    );
    report(
        "storage dir",
        ctx.files.storage_dir().is_dir(),
        &ctx.files.storage_dir().display().to_string(),
    );

    report("api base", true, ctx.api.base_url());
    match ctx.config.proxy.as_ref() {
        Some(proxy) => {
            let reachable = proxy_host_port(proxy.as_str()).map(|addr| {
                std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok()
            });
            match reachable {
                Some(true) => report("proxy", true, &format!("{} (reachable)", proxy.as_str())),
                Some(false) => {
                    report("proxy", false, &format!("{} (unreachable)", proxy.as_str()));
                    failures += 1;
                }
                None => report("proxy", true, proxy.as_str()),
            }
        }
        None => report("proxy", true, "direct connection"),
    }

    if ctx.config.max_storage_bytes > 0 {
        crate::service::sync_download::backfill_work_sizes(&ctx.files, &ctx.db).await?;
        let used = ctx.files.directory_size(ctx.files.storage_dir())?;
        let budget = ctx.config.max_storage_bytes;
        let within = used <= budget;
        report(
            "storage budget",
            within,
            &format!("{} of {} used", format_bytes(used), format_bytes(budget)),
        );
        if !within {
            failures += 1;
        }
    }

    if !args.offline {
        println!();
        print!("connectivity ... ");
        match ctx
            .api
            .works(&BrowseParams::new(1, 1, false, Order::CreateDate, false))
            .await
        {
            Ok(_) => println!("ok"),
            Err(err) => {
                println!("failed");
                println!("  {err}");
                failures += 1;
            }
        }
    }

    println!();
    if failures == 0 {
        println!("all checks passed");
    } else {
        println!("{failures} check(s) need attention");
    }
    Ok(())
}

fn report(label: &str, ok: bool, detail: &str) {
    let marker = if ok { "ok  " } else { "FAIL" };
    println!("{marker} {label:<15} {detail}");
}

/// Parse `scheme://[user:pass@]host:port` into a socket address for probing.
///
/// Returns `None` when the host is not a literal IP address, since resolving
/// DNS here would duplicate work the HTTP client already performs.
fn proxy_host_port(proxy: &str) -> Option<std::net::SocketAddr> {
    let rest = proxy.split_once("://").map(|(_, rest)| rest)?;
    let authority = rest.rsplit('@').next().unwrap_or(rest);
    let (host, port) = authority.rsplit_once(':')?;
    let host: std::net::IpAddr = host.parse().ok()?;
    let port: u16 = port.parse().ok()?;
    Some(std::net::SocketAddr::new(host, port))
}
