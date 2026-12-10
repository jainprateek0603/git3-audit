//! Command-line interface (clap derive): `scan`, `baseline`, `rules`, `explain`, `simulate`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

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
    /// List all rules.
    Rules,
    /// Explain one rule.
    Explain {
        /// Rule code or slug, e.g. G3101.
        id: String,
    },
    /// Write a baseline of current findings.
    Baseline,
    /// Run a command under Git 3.0 defaults and compare.
    Simulate {
        /// Command to run, after `--`.
        #[arg(last = true, required = true, value_name = "CMD")]
        cmd: Vec<String>,
    },
}

#[derive(Debug, Args)]
pub struct ScanArgs {
    /// Root of the tree to scan.
    #[arg(default_value = ".")]
    pub path: PathBuf,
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
    fn simulate_takes_trailing_command() {
        let cli = Cli::try_parse_from(["git3-audit", "simulate", "--", "make", "test"]).unwrap();
        match cli.command {
            Command::Simulate { cmd } => assert_eq!(cmd, ["make", "test"]),
            other => panic!("unexpected {other:?}"),
        }
    }
}
