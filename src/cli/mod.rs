//! Command-line interface: clap definitions and thin command handlers.

use clap::{Parser, Subcommand};

pub mod auth;
pub mod config;
pub mod context;
pub mod dl;
pub mod doctor;
pub mod info;
pub mod library;
pub mod open;
pub mod pl;
pub mod player;
pub mod review;
pub mod sync;
pub mod utils;
pub mod vote;

/// The top-level command line surface.
///
/// Kept in the library rather than `main.rs` so shell completion generation can
/// introspect the same definition the binary actually parses.
#[derive(Debug, Parser)]
#[command(
    name = "asmrone",
    version,
    about = "A terminal client for asmr.one",
    long_about = "Browse, download, and play ASMR works from asmr.one in your terminal."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Download works by id, search results, latest, popular, or recommendations.
    Dl(dl::DlArgs),
    /// Show a work's details.
    Info(info::InfoArgs),
    /// Manage works already on disk: list, store, verify, repair, and stats.
    Library(library::LibraryArgs),
    /// Open a stored work's directory in the file manager.
    Open(open::OpenArgs),
    /// Set ratings, comments, and listening status.
    Review(review::ReviewArgs),
    /// Manage local and cloud playlists.
    Pl(pl::PlArgs),
    /// Vote on tags or attach tags to a work.
    Vote(vote::VoteArgs),
    /// Push or pull review data to and from the cloud.
    Sync(sync::SyncArgs),
    /// Enter the interactive player.
    Player(player::PlayerArgs),
    /// Assorted helpers such as cover caching and VTT conversion.
    Utils(utils::UtilsArgs),
    /// View and edit settings such as the proxy and account.
    Config(config::ConfigArgs),
    /// Inspect or refresh the asmr.one login session.
    Auth(auth::AuthArgs),
    /// Check the environment, config, database, and connectivity.
    Doctor(doctor::DoctorArgs),
    /// Generate a shell completion script for this program.
    Completion(CompletionArgs),
}

/// Arguments for `asmrone completion`.
#[derive(Debug, clap::Args)]
pub struct CompletionArgs {
    /// Shell to generate a completion script for.
    #[arg(value_name = "SHELL", value_enum)]
    pub shell: clap_complete::Shell,
}
