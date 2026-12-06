//! `asmrone-master self` — build identity and installation management.
//!
//! This command is handled before the configuration and database are loaded so
//! that `self uninstall --all` still works after the data directory is gone.

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use std::path::Path;

use crate::storage::paths::AppPaths;

/// Product name printed by `self show`.
pub const PRODUCT: &str = "ASMRONE-MASTER";

/// Where the source and the published releases live.
pub const REPOSITORY: &str = "https://github.com/fireinrain/asmrone-master";

/// Raw installer URLs, reused so `self update` follows the same code path as a
/// fresh install instead of re-implementing architecture detection here.
#[cfg(not(windows))]
const INSTALL_SH: &str =
    "https://raw.githubusercontent.com/fireinrain/asmrone-master/master/install.sh";
#[cfg(windows)]
const INSTALL_PS1: &str =
    "https://raw.githubusercontent.com/fireinrain/asmrone-master/master/install.ps1";

#[derive(Debug, Args)]
pub struct SelfArgs {
    #[command(subcommand)]
    pub command: SelfCommand,
}

#[derive(Debug, Subcommand)]
pub enum SelfCommand {
    /// Print the version, build time, product name, and repository URL.
    Show,
    /// Download and install the latest release, replacing this binary.
    Update,
    /// Delete this binary; with `--all` also delete every local file.
    Uninstall {
        /// Also delete the data directory (`~/.asmrone-master`).
        #[arg(long)]
        all: bool,
    },
}

pub fn run(args: SelfArgs) -> Result<()> {
    match args.command {
        SelfCommand::Show => show(),
        SelfCommand::Update => update(),
        SelfCommand::Uninstall { all } => uninstall(all),
    }
}

fn show() -> Result<()> {
    println!("{PRODUCT}");
    println!("version:  {}", env!("CARGO_PKG_VERSION"));
    println!("built:    {}", build_time());
    println!("repo:     {REPOSITORY}");
    Ok(())
}

/// Compile time stamped by `build.rs`, rendered in UTC.
fn build_time() -> String {
    let epoch: i64 = option_env!("ASMRONE_BUILD_EPOCH")
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(epoch, 0)
        .map(|utc| utc.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn update() -> Result<()> {
    let exe = current_exe()?;
    println!("update will replace");
    println!("  {}", exe.display());
    println!("with the latest release from {REPOSITORY}");
    if !confirm("continue?")? {
        println!("aborted; nothing was changed");
        return Ok(());
    }
    install_latest(&exe)?;
    println!("update finished; run `asmrone-master self show` to verify");
    Ok(())
}

fn uninstall(all: bool) -> Result<()> {
    let exe = current_exe()?;
    let paths = AppPaths::discover().context("cannot locate the application directory")?;

    println!("uninstall will remove");
    println!("  binary  {}", exe.display());
    if all {
        println!("  data    {}", paths.root().display());
    } else {
        println!(
            "  data    kept (pass `--all` to delete {})",
            paths.root().display()
        );
    }
    if !confirm("continue?")? {
        println!("aborted; nothing was changed");
        return Ok(());
    }

    if all {
        remove_data(paths.root())?;
    }
    remove_binary(&exe)
}

fn current_exe() -> Result<std::path::PathBuf> {
    std::env::current_exe().context("cannot locate the running binary")
}

/// Ask for an explicit `y` on a terminal.
///
/// Anything else, including an empty line or a closed stdin, counts as a
/// refusal, so an unattended shell can never trigger a destructive action.
fn confirm(prompt: &str) -> Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};

    if !std::io::stdin().is_terminal() {
        bail!("confirmation needs an interactive terminal; run this command directly in a shell");
    }
    print!("{prompt} [y/N] ");
    std::io::stdout()
        .flush()
        .context("cannot write the confirmation prompt")?;

    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("cannot read the confirmation")?;
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn remove_data(root: &Path) -> Result<()> {
    if !root.exists() {
        println!("data directory {} does not exist", root.display());
        return Ok(());
    }
    std::fs::remove_dir_all(root).with_context(|| format!("cannot delete {}", root.display()))?;
    println!("removed {}", root.display());
    Ok(())
}

#[cfg(not(windows))]
fn remove_binary(exe: &Path) -> Result<()> {
    match std::fs::remove_file(exe) {
        Ok(()) => {
            println!("removed {}", exe.display());
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            println!("{} is already gone", exe.display());
            Ok(())
        }
        Err(err) => Err(err).with_context(|| format!("cannot delete {}", exe.display())),
    }
}

/// Windows keeps a running image locked, so the file is moved aside and a
/// detached shell deletes it once this process has exited.
#[cfg(windows)]
fn remove_binary(exe: &Path) -> Result<()> {
    let stale = stale_path(exe);
    let _ = std::fs::remove_file(&stale);
    std::fs::rename(exe, &stale).with_context(|| format!("cannot delete {}", exe.display()))?;
    schedule_delete(&stale);
    println!("removed {} once this process exits", exe.display());
    Ok(())
}

#[cfg(not(windows))]
fn install_latest(exe: &Path) -> Result<()> {
    let dir = exe
        .parent()
        .context("the running binary has no parent directory")?;
    let script = format!(
        "if command -v curl >/dev/null 2>&1; then curl -fsSL '{INSTALL_SH}' | sh; \
         elif command -v wget >/dev/null 2>&1; then wget -qO- '{INSTALL_SH}' | sh; \
         else echo 'error: need curl or wget to download the installer' >&2; exit 1; fi"
    );
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(script)
        .env("ASMRONE_INSTALL_DIR", dir)
        .status()
        .context("cannot start the installer")?;
    if !status.success() {
        bail!("the installer exited with {status}");
    }
    Ok(())
}

/// Windows refuses to overwrite a running executable, so the current binary is
/// moved aside first and restored if the installer fails.
#[cfg(windows)]
fn install_latest(exe: &Path) -> Result<()> {
    let dir = exe
        .parent()
        .context("the running binary has no parent directory")?;
    let stale = stale_path(exe);
    let _ = std::fs::remove_file(&stale);
    std::fs::rename(exe, &stale).with_context(|| format!("cannot move {} aside", exe.display()))?;

    let command = format!(
        "$s = (Invoke-WebRequest -UseBasicParsing -Uri '{INSTALL_PS1}').Content; \
         & ([scriptblock]::Create($s)) -InstallDir '{}'",
        dir.display()
    );
    let status = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &command,
        ])
        .status();

    match status {
        Ok(status) if status.success() => {
            schedule_delete(&stale);
            Ok(())
        }
        Ok(status) => {
            let _ = std::fs::rename(&stale, exe);
            bail!("the installer exited with {status}; the previous binary was restored")
        }
        Err(err) => {
            let _ = std::fs::rename(&stale, exe);
            Err(err).context("cannot start PowerShell; the previous binary was restored")
        }
    }
}

#[cfg(windows)]
fn stale_path(exe: &Path) -> std::path::PathBuf {
    let name = exe
        .file_name()
        .map(|name| format!("{}.old", name.to_string_lossy()))
        .unwrap_or_else(|| "asmrone-master.exe.old".to_string());
    exe.with_file_name(name)
}

/// `ping` is the portable stand-in for `sleep` on Windows shells.
#[cfg(windows)]
fn schedule_delete(path: &Path) {
    let script = format!(
        "ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"",
        path.display()
    );
    let _ = std::process::Command::new("cmd")
        .args(["/C", &script])
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[test]
    fn show_parses_without_extra_arguments() {
        crate::cli::Cli::try_parse_from(["asmrone", "self", "show"]).expect("`self show` parses");
    }

    #[test]
    fn uninstall_accepts_all() {
        let cli = crate::cli::Cli::try_parse_from(["asmrone", "self", "uninstall", "--all"])
            .expect("`self uninstall --all` parses");
        match cli.command {
            Some(crate::cli::Command::SelfCmd(SelfArgs {
                command: SelfCommand::Uninstall { all },
            })) => assert!(all),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn build_time_is_stamped() {
        assert_ne!(build_time(), "unknown");
    }
}
