//! `git3-audit` library: static scan for assumptions that Git 3.0 breaks.
//!
//! The library API is unstable until 1.0. The static scan never executes git
//! or any code from the scanned repository.

pub mod analyze;
pub mod classify;
pub mod cli;
pub mod config;
pub mod discover;
pub mod engine;
pub mod extract;
pub mod report;
pub mod rules;
pub mod simulate;
pub mod source;
pub mod suppress;
pub mod version;

mod error;

pub use engine::{ScanOptions, ScanReport, scan};
pub use error::{Error, Exit};

use cli::{Cli, Command};

/// Run one CLI invocation and return the process exit status.
pub fn run(cli: Cli) -> Result<Exit, Error> {
    match cli.command {
        Command::Scan(args) => {
            let options = ScanOptions { root: args.path };
            let report = scan(&options)?;
            report::human::print(&report);
            Ok(if report.findings.is_empty() {
                Exit::Clean
            } else {
                Exit::Findings
            })
        }
        Command::Rules => not_implemented("rules"),
        Command::Explain { id } => not_implemented(&format!("explain {id}")),
        Command::Baseline => not_implemented("baseline"),
        Command::Simulate { .. } => not_implemented("simulate"),
    }
}

fn not_implemented(what: &str) -> Result<Exit, Error> {
    eprintln!("git3-audit: `{what}` is not implemented yet");
    Ok(Exit::Usage)
}
