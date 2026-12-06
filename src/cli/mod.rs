//! Command-line interface: clap definitions and thin command handlers.

use clap::{Parser, Subcommand};

pub mod auth;
pub mod browse;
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
pub mod self_cmd;
pub mod sync;
pub mod table;
pub mod utils;
pub mod vote;

/// clap value parser accepting `RJ01685011`, `VJ123456`, `BJ123456`, and bare
/// integers, so work ids can be pasted straight from the asmr.one website.
pub fn work_id(raw: &str) -> std::result::Result<i64, String> {
    crate::domain::id::parse_work_id(raw)
}

/// Build a closed-set value parser that also reports its candidates.
///
/// A plain `fn(&str) -> Result<T, _>` parser accepts the same inputs, but
/// `clap` cannot see its value space, so shell completion falls back to
/// filename completion. Wrapping [`clap::builder::PossibleValuesParser`] keeps
/// the candidate list visible to `clap_complete` while the closure still maps
/// each accepted string onto the real enum.
pub fn choices<T, F>(
    candidates: impl IntoIterator<Item = clap::builder::PossibleValue>,
    parse: F,
) -> clap::builder::ValueParser
where
    T: Clone + Send + Sync + 'static,
    F: Fn(&str) -> std::result::Result<T, String> + Clone + Send + Sync + 'static,
{
    use clap::builder::TypedValueParser as _;
    clap::builder::PossibleValuesParser::new(candidates)
        .try_map(move |raw: String| parse(&raw))
        .into()
}

/// Value parser that suggests a candidate set but accepts any other input.
///
/// Used by open-ended filters such as `--age`/`--lang`: asmr.one keeps adding
/// values there, so rejecting unknown input would be worse than losing the
/// completion hint.
#[derive(Clone, Debug)]
pub struct SuggestingParser {
    candidates: Vec<clap::builder::PossibleValue>,
}

impl SuggestingParser {
    pub fn new(candidates: impl IntoIterator<Item = clap::builder::PossibleValue>) -> Self {
        Self {
            candidates: candidates.into_iter().collect(),
        }
    }
}

impl clap::builder::TypedValueParser for SuggestingParser {
    type Value = String;

    fn parse_ref(
        &self,
        _cmd: &clap::Command,
        _arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> std::result::Result<Self::Value, clap::Error> {
        Ok(value.to_string_lossy().into_owned())
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(self.candidates.iter().cloned()))
    }
}

/// Display name for a canonical id (`RJ123456`, `VJ123456`, `BJ123456`).
///
/// All three families share one integer id space, so formatting with a
/// hard-coded `RJ` prefix would mislabel every VJ/BJ work. Ids outside the
/// known ranges (for example bare remote ids) fall back to the raw number.
pub fn label(id: i64) -> String {
    crate::domain::id::id_to_source_name(id).unwrap_or_else(|_| id.to_string())
}

/// The top-level command line surface.
///
/// Kept in the library rather than `main.rs` so shell completion generation can
/// introspect the same definition the binary actually parses.
#[derive(Debug, Parser)]
#[command(
    name = "asmrone-master",
    version,
    about = "A terminal client for asmr.one",
    long_about = "Browse, download, and play ASMR works from asmr.one in your terminal."
)]
pub struct Cli {
    /// Render listings as a table that adapts to the terminal width.
    ///
    /// Long fields are shortened with `...` instead of pushing the line past
    /// the right edge, which keeps wide CJK titles readable in narrow windows.
    #[arg(long, global = true)]
    pub pretty: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Discover works without downloading: latest, popular, recommendations, search.
    Browse(browse::BrowseArgs),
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
    /// Show build details and manage this installation.
    #[command(name = "self")]
    SelfCmd(self_cmd::SelfArgs),
    /// Generate a shell completion script for this program.
    Completion(CompletionArgs),
}

/// Arguments for `asmrone-master completion`.
#[derive(Debug, clap::Args)]
pub struct CompletionArgs {
    /// Shell to generate a completion script for.
    #[arg(value_name = "SHELL", value_enum)]
    pub shell: clap_complete::Shell,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory as _;

    /// Candidate values clap will hand to the completion generator for `arg`.
    fn candidates(path: &[&str], arg: &str) -> Vec<String> {
        let cmd = Cli::command();
        let mut current = cmd.clone();
        for name in path {
            current = current
                .find_subcommand_mut(*name)
                .unwrap_or_else(|| panic!("missing subcommand `{name}`"))
                .clone();
        }
        let target = current
            .get_arguments()
            .find(|candidate| candidate.get_id() == arg)
            .unwrap_or_else(|| panic!("missing argument `{arg}`"));
        target
            .get_value_parser()
            .possible_values()
            .map(|values| values.map(|value| value.get_name().to_string()).collect())
            .unwrap_or_default()
    }

    /// A closed set that lost its candidates would silently degrade shell
    /// completion to filename completion, so every enum-backed flag is pinned.
    #[test]
    fn closed_sets_expose_their_candidates() {
        assert_eq!(candidates(&["browse", "latest"], "sort").len(), 10);
        assert_eq!(candidates(&["browse", "search"], "sort").len(), 10);
        assert_eq!(candidates(&["dl", "latest"], "sort").len(), 10);

        assert_eq!(
            candidates(&["review"], "progress"),
            [
                "marked",
                "listening",
                "listened",
                "replay",
                "postponed",
                "none"
            ]
        );
        assert_eq!(
            candidates(&["config", "tags"], "strategy"),
            ["common_only", "accept_all", "except_rejected"]
        );
        assert_eq!(candidates(&["config", "tagger"], "name"), ["tag", "tagw"]);
        assert_eq!(candidates(&["pl", "create"], "privacy"), ["0", "1", "2"]);
        assert_eq!(candidates(&["completion"], "shell").len(), 5);
    }

    /// Open-ended filters suggest values but must keep accepting anything else.
    #[test]
    fn open_filters_only_suggest() {
        assert_eq!(candidates(&["browse", "search"], "age"), ["all", "r18"]);
        assert_eq!(
            candidates(&["browse", "search"], "lang"),
            ["JPN", "CHI", "ENG", "KOR"]
        );
        Cli::try_parse_from(["asmrone", "browse", "search", "--age", "new-tier"])
            .expect("unknown age still parses");
        Cli::try_parse_from(["asmrone", "browse", "search", "--lang", "DEU"])
            .expect("unknown language still parses");
    }

    /// The helpers must reject values outside the advertised set.
    #[test]
    fn closed_sets_reject_unknown_values() {
        Cli::try_parse_from(["asmrone", "browse", "latest", "--sort", "bogus"])
            .expect_err("unknown sort key is rejected");
        Cli::try_parse_from(["asmrone", "config", "tagger", "tagx"])
            .expect_err("unknown tagger is rejected");
        Cli::try_parse_from(["asmrone", "pl", "create", "demo", "--privacy", "5"])
            .expect_err("out-of-range privacy is rejected");
    }

    /// Short strategy aliases stay accepted even though they are not advertised.
    #[test]
    fn strategy_aliases_remain_accepted() {
        Cli::try_parse_from(["asmrone", "config", "tags", "--strategy", "all"])
            .expect("short alias parses");
    }

    /// Generate the completion script clap would emit for `shell`.
    fn script(shell: clap_complete::Shell) -> String {
        use std::io::Write as _;

        let mut cmd = Cli::command();
        let name = cmd.get_name().to_string();
        let mut buffer = Vec::new();
        clap_complete::generate(shell, &mut cmd, name, &mut buffer);
        buffer.flush().expect("completion script flushes");
        String::from_utf8(buffer).expect("completion script is utf-8")
    }

    /// Whether `token` appears in `haystack` as a standalone token.
    ///
    /// A naive `contains` check is wrong here: `--page` is a prefix of
    /// `--page-size`, so a missing `--page` on one subcommand would still be
    /// reported as present as long as `--page-size` appears anywhere else.
    fn has_token(haystack: &str, token: &str) -> bool {
        haystack.match_indices(token).any(|(start, _)| {
            let after = haystack[start + token.len()..].chars().next();
            let before = haystack[..start].chars().next_back();
            let closes = |c: Option<char>| !matches!(c, Some(c) if c.is_ascii_alphanumeric() || c == '-' || c == '_');
            closes(after) && closes(before)
        })
    }

    /// How a shell spells a long option inside its generated script.
    ///
    /// `Arg::get_long` yields the bare name, so the `--` prefix has to be
    /// re-added for every spelling.
    fn option_token(shell: clap_complete::Shell, long: &str) -> String {
        match shell {
            clap_complete::Shell::Fish => format!("-l {long}"),
            clap_complete::Shell::PowerShell => format!("'--{long}'"),
            _ => format!("--{long}"),
        }
    }

    /// How a shell spells a subcommand name inside its generated script.
    fn subcommand_token(shell: clap_complete::Shell, name: &str) -> String {
        match shell {
            clap_complete::Shell::Fish => format!("-a \"{name}\""),
            _ => name.to_string(),
        }
    }

    /// Every subcommand path paired with the long options it declares.
    fn command_tree() -> Vec<(Vec<String>, Vec<String>)> {
        fn walk(
            cmd: &clap::Command,
            path: &mut Vec<String>,
            sink: &mut Vec<(Vec<String>, Vec<String>)>,
        ) {
            let options = cmd
                .get_arguments()
                .filter(|arg| !arg.is_positional())
                .filter_map(|arg| arg.get_long())
                .filter(|long| *long != "help" && *long != "version")
                .map(str::to_string)
                .collect();
            sink.push((path.clone(), options));
            for sub in cmd.get_subcommands() {
                path.push(sub.get_name().to_string());
                walk(sub, path, sink);
                path.pop();
            }
        }

        let mut sink = Vec::new();
        walk(&Cli::command(), &mut Vec::new(), &mut sink);
        sink
    }

    /// The guard that keeps `has_token` honest: prefixes must not count.
    #[test]
    fn token_match_respects_boundaries() {
        assert!(has_token("opts=\"-h --help --page --page-size\"", "--page"));
        assert!(has_token(
            "opts=\"-h --help --page --page-size\"",
            "--page-size"
        ));
        assert!(!has_token("opts=\"-h --help --page-size\"", "--page"));
        assert!(!has_token("opts=\"-h --help --page --page-size\"", "--pag"));
    }

    /// A subcommand or option that exists in `clap` but never reaches the
    /// generated script is invisible to shell completion, so every shell is
    /// checked against the full command tree.
    #[test]
    fn every_command_and_option_reaches_the_script() {
        let tree = command_tree();
        assert!(tree.len() > 60, "expected a deep command tree");

        for shell in [
            clap_complete::Shell::Bash,
            clap_complete::Shell::Zsh,
            clap_complete::Shell::Fish,
            clap_complete::Shell::PowerShell,
        ] {
            let text = script(shell);

            for (path, options) in &tree {
                if let Some(name) = path.last() {
                    let token = subcommand_token(shell, name);
                    assert!(
                        has_token(&text, &token),
                        "{shell:?} script is missing subcommand `{name}` at `{}`",
                        path.join(" ")
                    );
                }
                for long in options {
                    let token = option_token(shell, long);
                    assert!(
                        has_token(&text, &token),
                        "{shell:?} script is missing `--{long}` at `{}`",
                        path.join(" ")
                    );
                }
            }
        }
    }
}
