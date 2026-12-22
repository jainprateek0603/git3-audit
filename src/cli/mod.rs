//! Command-line interface (clap derive): `scan`, `baseline`, `rules`, `explain`, `simulate`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::config::FailOn;
use crate::report::Sink;
use crate::rules::Confidence;
use crate::version::GitVersion;

/// Find the assumptions in your scripts, CI and hooks that Git 3.0 breaks.
#[derive(Debug, Parser)]
#[command(name = "git3-audit", version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Scan a directory tree (default: current directory).
    Scan(ScanArgs),
    /// List all rules with severity, confidence and status.
    Rules,
    /// Explain one rule: why it breaks, fixes, examples, how to ignore it.
    Explain {
        /// Rule code or name, e.g. G3101 or refs-file-read.
        #[arg(value_name = "RULE")]
        id: String,
    },
    /// Write the current findings to a baseline file, for `scan --baseline`.
    ///
    /// Findings that the config or a comment ignores, or that are below
    /// --min-confidence, are not in it. Run it again to drop fixed entries;
    /// that also accepts new findings, so read the counts it prints.
    Baseline(BaselineArgs),
    /// Run a command under Git 3.0 defaults and compare.
    Simulate {
        /// Command to run, after `--`.
        #[arg(last = true, required = true, value_name = "CMD")]
        cmd: Vec<String>,
    },
}

/// What to scan and which findings count, the same for `scan` and `baseline`.
#[derive(Debug, Args)]
pub struct SelectArgs {
    /// Root of the tree to scan.
    #[arg(default_value = ".")]
    pub path: PathBuf,
    /// Hide findings below this confidence: high, medium, low.
    #[arg(long, value_name = "LEVEL")]
    pub min_confidence: Option<Confidence>,
    /// Use this config file instead of `<PATH>/.git3-audit.toml`.
    #[arg(long, value_name = "FILE", conflicts_with = "no_config")]
    pub config: Option<PathBuf>,
    /// Ignore `<PATH>/.git3-audit.toml`.
    #[arg(long)]
    pub no_config: bool,
    /// Ignore `git3-audit: ignore[…]` comments (audits of untrusted changes).
    #[arg(long)]
    pub no_inline_ignores: bool,
}

#[derive(Debug, Args)]
pub struct BaselineArgs {
    #[command(flatten)]
    pub select: SelectArgs,
    /// File to write [default: <PATH>/.git3-audit-baseline.json].
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ScanArgs {
    #[command(flatten)]
    pub select: SelectArgs,
    /// Hide the findings listed in this file (see `git3-audit baseline`), so
    /// that only new ones are reported and fail the run.
    #[arg(long, value_name = "FILE")]
    pub baseline: Option<PathBuf>,
    /// Scan only the files listed in this file, or on stdin for `-`: one per
    /// line, or separated by NUL. Paths are relative to PATH.
    #[arg(long, value_name = "FILE")]
    pub files_from: Option<PathBuf>,
    /// Report sink, repeatable: human, json, sarif or github, optionally
    /// `=<file>` (default: human to stdout). `github` prints annotations for
    /// GitHub Actions and adds a table to `$GITHUB_STEP_SUMMARY`.
    #[arg(long = "report", value_name = "FMT[=PATH]")]
    pub reports: Vec<Sink>,
    /// Category of the SARIF report: keeps several uploads for one commit apart.
    #[arg(long, value_name = "NAME", value_parser = category)]
    pub sarif_category: Option<String>,
    /// Also write suppressed findings to the SARIF report. GitHub shows them
    /// as open alerts, so leave this off for uploads to code scanning.
    #[arg(long)]
    pub sarif_suppressed: bool,
    /// Exit 1 on findings at or above this severity: error, warning, note, never.
    #[arg(long, value_name = "LEVEL")]
    pub fail_on: Option<FailOn>,
    /// Oldest Git the fixes must work on (default 2.25).
    #[arg(long, value_name = "VERSION")]
    pub min_git: Option<GitVersion>,
    /// Warn about ignore comments and `[[ignore]]` entries in the config that
    /// match no finding.
    #[arg(long)]
    pub report_unused_ignores: bool,
    /// Exit 1 on ignore comments that name no rule and so hide every rule.
    #[arg(long, conflicts_with = "no_inline_ignores")]
    pub deny_blanket_ignores: bool,
}

fn category(s: &str) -> Result<String, String> {
    if s.trim_matches(|c: char| c == '/' || c.is_whitespace())
        .is_empty()
    {
        return Err("the category is empty".into());
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn scan_flags_parse() {
        let cli = Cli::try_parse_from([
            "git3-audit",
            "scan",
            "repo",
            "--report",
            "json=r.json",
            "--report",
            "human",
            "--fail-on",
            "warning",
            "--min-confidence",
            "low",
            "--min-git",
            "2.28",
            "--no-inline-ignores",
        ])
        .unwrap();
        let Command::Scan(a) = cli.command else {
            panic!("not scan")
        };
        assert_eq!(a.reports.len(), 2);
        assert_eq!(a.fail_on, Some(FailOn::Warning));
        assert_eq!(a.select.min_confidence, Some(Confidence::Low));
        assert_eq!(a.min_git, Some(GitVersion::new(2, 28, 0)));
        assert!(a.select.no_inline_ignores);
        assert!(Cli::try_parse_from(["git3-audit", "scan", "--fail-on", "x"]).is_err());
        assert!(Cli::try_parse_from(["git3-audit", "scan", "--sarif-category", "/"]).is_err());
        assert!(
            Cli::try_parse_from(["git3-audit", "scan", "--config", "a", "--no-config"]).is_err()
        );
    }

    #[test]
    fn simulate_takes_trailing_command() {
        let cli = Cli::try_parse_from(["git3-audit", "simulate", "--", "make", "test"]).unwrap();
        match cli.command {
            Command::Simulate { cmd } => assert_eq!(cmd, ["make", "test"]),
            other => panic!("unexpected {other:?}"),
        }
    }
}
