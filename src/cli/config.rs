use std::path::Path;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use crate::cli::context::AppContext;
use crate::storage::config::{Config, ProxyUrl, parse_size_limit};
use crate::storage::files::format_bytes;

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the config file path and its current contents.
    Show,
    /// Print the config file path and the directory layout.
    Path,
    /// Manage the network proxy.
    Proxy {
        #[command(subcommand)]
        command: ProxyCommand,
    },
    /// Set the account used to sign in.
    Account {
        /// Username to authenticate with.
        #[arg(value_name = "USER")]
        username: String,
        /// Password to authenticate with.
        #[arg(value_name = "PASSWORD")]
        password: String,
    },
    /// Set the API host, for example `api.asmr.one`.
    Channel {
        /// Host name or full URL of the API endpoint.
        #[arg(value_name = "HOST")]
        host: String,
    },
    /// Set the default download directory.
    DownloadDir {
        /// Directory used for downloads.
        #[arg(value_name = "PATH")]
        path: String,
    },
    /// Set the default library directory.
    StorageDir {
        /// Directory used for the stored library.
        #[arg(value_name = "PATH")]
        path: String,
    },
    /// Set or clear the library storage budget.
    Budget {
        /// Limit such as `10MB`, `1.5GB`, `2TB`, or `unlimited` to disable.
        #[arg(value_name = "SIZE")]
        size: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProxyCommand {
    /// Route requests through a proxy; http, https, and socks5 are supported.
    Set {
        /// Proxy URL, for example `socks5://127.0.0.1:1080`.
        #[arg(value_name = "URL")]
        url: String,
    },
    /// Stop using a proxy and connect directly.
    Clear,
    /// Print the proxy currently in use.
    Show,
}

pub async fn run(ctx: &AppContext, args: ConfigArgs) -> Result<()> {
    let file = ctx.paths.config_file();
    match args.command {
        ConfigCommand::Show => show(&file),
        ConfigCommand::Path => path(ctx),
        ConfigCommand::Proxy { command } => proxy(&file, command),
        ConfigCommand::Account { username, password } => {
            update(&file, "username", toml_edit::value(username))?;
            update(&file, "password", toml_edit::value(password))?;
            println!("updated account credentials");
            Ok(())
        }
        ConfigCommand::Channel { host } => {
            update(&file, "api_channel", toml_edit::value(host))?;
            println!("updated API channel");
            Ok(())
        }
        ConfigCommand::DownloadDir { path } => {
            update(&file, "download_path", toml_edit::value(path))?;
            println!("updated download directory");
            Ok(())
        }
        ConfigCommand::StorageDir { path } => {
            update(&file, "storage_path", toml_edit::value(path))?;
            println!("updated library directory");
            Ok(())
        }
        ConfigCommand::Budget { size } => budget(&file, size.as_deref()),
    }
}

fn budget(file: &Path, size: Option<&str>) -> Result<()> {
    let Some(size) = size else {
        let config = Config::load(file)?;
        let limit = config.max_storage_bytes;
        if limit == 0 {
            println!("storage budget: unlimited");
        } else {
            println!("storage budget: {} ({limit} bytes)", format_bytes(limit));
        }
        return Ok(());
    };
    let bytes = parse_size_limit(size).map_err(anyhow::Error::msg)?;
    let value = if size.chars().any(|c| c.is_alphabetic()) || bytes > i64::MAX as u64 {
        toml_edit::value(size.trim())
    } else {
        toml_edit::value(bytes as i64)
    };
    update(file, "max_storage_bytes", value)?;
    if bytes == 0 {
        println!("storage budget cleared; downloads are unlimited");
    } else {
        println!(
            "storage budget set to {} ({bytes} bytes)",
            format_bytes(bytes)
        );
    }
    Ok(())
}

fn show(file: &Path) -> Result<()> {
    let body =
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    println!("# {}", file.display());
    print!("{body}");
    Ok(())
}

fn path(ctx: &AppContext) -> Result<()> {
    let paths = &ctx.paths;
    println!("root        {}", paths.root().display());
    println!("config      {}", paths.config_file().display());
    println!("data        {}", paths.data_dir().display());
    println!("download    {}", paths.download_dir().display());
    println!("storage     {}", paths.storage_dir().display());
    println!("cache       {}", paths.cache_dir().display());
    println!("log         {}", paths.log_dir().display());
    Ok(())
}

fn proxy(file: &Path, command: ProxyCommand) -> Result<()> {
    match command {
        ProxyCommand::Set { url } => {
            let proxy = ProxyUrl::parse(&url)?;
            update(file, "proxy", toml_edit::value(proxy.as_str()))?;
            println!("proxy set to {proxy}");
        }
        ProxyCommand::Clear => {
            update(file, "proxy", toml_edit::value(""))?;
            println!("proxy cleared; connecting directly");
        }
        ProxyCommand::Show => {
            let config = Config::load(file)?;
            match config.proxy {
                Some(proxy) => println!("{proxy}"),
                None => println!("no proxy configured; connecting directly"),
            }
        }
    }
    Ok(())
}

/// Rewrite a single top-level key while preserving comments and formatting.
fn update(file: &Path, key: &str, value: toml_edit::Item) -> Result<()> {
    let body =
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let mut doc = body
        .parse::<toml_edit::DocumentMut>()
        .with_context(|| format!("{} is not valid TOML", file.display()))?;
    doc[key] = value;
    let rendered = doc.to_string();
    toml::from_str::<Config>(&rendered)
        .with_context(|| format!("changing `{key}` would make the config invalid"))?;
    std::fs::write(file, rendered).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(())
}
