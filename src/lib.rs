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
        eprintln!("git3-audit: warning: {}", report::text::log(&w));
    }
    let fail_on = policy.fail_on;
    let sarif = report::sarif::Options {
        category: args.sarif_category,
        suppressed: args.sarif_suppressed,
        prefix: discover::path_in_repo(&args.path),
    };
    let mut options = ScanOptions::new(args.path);
    options.policy = policy;
    let report = scan(&options)?;
    for sink in &sinks {
        write_sink(sink, &report, &options.policy, &sarif)?;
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

fn write_sink(
    sink: &Sink,
    report: &ScanReport,
    policy: &Policy,
    sarif: &report::sarif::Options,
) -> Result<(), Error> {
    let text = match sink.format {
        Format::Human if sink.path.is_none() => {
            let on_github = std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true");
            let token = on_github.then(report::github::token).transpose()?;
            return report::human::print(report, token.as_deref()).map_err(|source| Error::Write {
                path: "<stdout>".into(),
                source,
            });
        }
        Format::Human => report::human::render(report, false),
        Format::Json => report::text::json(&report::json::render(report)),
        Format::Sarif => {
            let out = report::sarif::render(report, policy, rules::RULES, sarif);
            for w in &out.warnings {
                eprintln!("git3-audit: warning: sarif: {w}");
            }
            report::text::json(&out.text)
        }
        Format::Github => return write_github(sink, report, &sarif.prefix),
    };
    write_text(sink, &text)
}

/// Annotations to the sink, then the step summary. The runner sets
/// `GITHUB_STEP_SUMMARY`; without it there is only the first part.
fn write_github(sink: &Sink, report: &ScanReport, prefix: &str) -> Result<(), Error> {
    use report::github;
    let file = std::env::var_os("GITHUB_STEP_SUMMARY").filter(|v| !v.is_empty());
    let file = file.map(std::path::PathBuf::from);
    let summary = file
        .as_deref()
        .and_then(|f| github::summary(report, prefix, github::summary_room(f)));
    let text = github::render(report, prefix, summary.as_ref(), &github::token()?);
    write_text(sink, &text)?;
    match (file, summary) {
        (Some(path), Some(s)) => {
            github::append(&path, &s.text).map_err(|source| Error::Write { path, source })?;
        }
        (Some(_), None) => eprintln!(
            "git3-audit: warning: github: no step summary, the file of this step is already at GitHub's limit of 1 MiB"
        ),
        (None, _) => eprintln!(
            "git3-audit: note: github: GITHUB_STEP_SUMMARY is not set (not in GitHub Actions?), so no step summary was written"
        ),
    }
    Ok(())
}

fn write_text(sink: &Sink, text: &str) -> Result<(), Error> {
    match &sink.path {
        None => print_stdout(text).map(drop),
        Some(p) => std::fs::write(p, text).map_err(|source| Error::Write {
            path: p.clone(),
            source,
        }),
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
        .map_err(|source| Error::Write {
            path: "<stdout>".into(),
            source,
        })?;
    Ok(Exit::Clean)
}

fn not_implemented(what: &str) -> Result<Exit, Error> {
    eprintln!("git3-audit: `{what}` is not implemented yet");
    Ok(Exit::Usage)
}
