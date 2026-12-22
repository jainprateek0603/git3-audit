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

pub use engine::{ScanOptions, ScanReport, scan, scan_with};
pub use error::{Error, Exit};

use cli::{Cli, Command, ScanArgs};
use config::{ConfigSource, Overrides, Policy};
use report::{Format, Sink};

/// Run one CLI invocation and return the process exit status.
pub fn run(cli: Cli) -> Result<Exit, Error> {
    match cli.command {
        Command::Scan(args) => run_scan(args),
        Command::Rules => print_stdout(&rules::doc::list(rules::RULES)),
        Command::Explain { id } => explain(&id),
        Command::Baseline => not_implemented("baseline"),
        Command::Simulate { .. } => not_implemented("simulate"),
    }
}

fn run_scan(args: ScanArgs) -> Result<Exit, Error> {
    let source = match (args.config, args.no_config) {
        (Some(p), _) => ConfigSource::File(p),
        (None, true) => ConfigSource::None,
        (None, false) => ConfigSource::Discover,
    };
    let over = Overrides {
        min_git: args.min_git,
        fail_on: args.fail_on,
        min_confidence: args.min_confidence,
        no_inline_ignores: args.no_inline_ignores,
    };
    let mut sinks = args.reports;
    if sinks.is_empty() {
        sinks.push(Sink {
            format: Format::Human,
            path: None,
        });
    }
    if sinks.iter().filter(|s| s.path.is_none()).count() > 1 {
        return Err(Error::Usage(
            "only one --report can go to stdout; give the others `=<file>`".into(),
        ));
    }
    let (policy, warnings) = Policy::resolve(&args.path, &source, &over, rules::RULES)?;
    for w in warnings {
        eprintln!("git3-audit: warning: {w}");
    }
    let fail_on = policy.fail_on;
    let mut options = ScanOptions::new(args.path);
    options.policy = policy;
    let report = scan(&options)?;
    for sink in &sinks {
        write_sink(sink, &report)?;
    }
    report::human::print_diagnostics(&report);
    Ok(
        if report.findings.iter().any(|f| fail_on.fails(f.severity)) {
            Exit::Findings
        } else {
            Exit::Clean
        },
    )
}

fn write_sink(sink: &Sink, report: &ScanReport) -> Result<(), Error> {
    let io = |path: &std::path::Path| {
        let path = path.to_owned();
        move |source| Error::Io { path, source }
    };
    match (&sink.path, sink.format) {
        (None, Format::Human) => {
            report::human::print(report).map_err(io(std::path::Path::new("<stdout>")))
        }
        (None, Format::Json) => print_stdout(&report::json::render(report)).map(drop),
        (Some(p), f) => {
            let text = match f {
                Format::Human => report::human::render(report, false),
                Format::Json => report::json::render(report),
            };
            std::fs::write(p, text).map_err(io(p))
        }
    }
}

fn explain(id: &str) -> Result<Exit, Error> {
    let rule = rules::find(rules::RULES, id).ok_or_else(|| {
        Error::Usage(format!(
            "unknown rule {id:?}; `git3-audit rules` lists all codes and names"
        ))
    })?;
    print_stdout(&rules::doc::page(rule.meta()))
}

fn print_stdout(text: &str) -> Result<Exit, Error> {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|source| Error::Io {
            path: "<stdout>".into(),
            source,
        })?;
    Ok(Exit::Clean)
}

fn not_implemented(what: &str) -> Result<Exit, Error> {
    eprintln!("git3-audit: `{what}` is not implemented yet");
    Ok(Exit::Usage)
}
