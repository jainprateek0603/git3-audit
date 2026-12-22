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

use cli::{BaselineArgs, Cli, Command, ScanArgs, SelectArgs};
use config::{ConfigSource, Overrides, Policy};
use discover::FileList;
use report::{Format, Sink};
use suppress::baseline::{BASELINE_FILE, Baseline};

/// Run one CLI invocation and return the process exit status.
pub fn run(cli: Cli) -> Result<Exit, Error> {
    match cli.command {
        Command::Scan(args) => run_scan(args),
        Command::Rules => print_stdout(&rules::doc::list(rules::RULES)),
        Command::Explain { id } => explain(&id),
        Command::Baseline(args) => run_baseline(args),
        Command::Simulate { .. } => not_implemented("simulate"),
    }
}

fn run_scan(args: ScanArgs) -> Result<Exit, Error> {
    let over = Overrides {
        min_git: args.min_git,
        fail_on: args.fail_on,
        report_unused_ignores: args.report_unused_ignores,
        deny_blanket_ignores: args.deny_blanket_ignores,
        ..Overrides::default()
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
    let mut policy = resolve(&args.select, over)?;
    policy.baseline = args.baseline.as_deref().map(Baseline::load).transpose()?;
    let fail_on = policy.fail_on;
    let root = args.select.path;
    let sarif = report::sarif::Options {
        category: args.sarif_category,
        suppressed: args.sarif_suppressed,
        prefix: discover::path_in_repo(&root),
    };
    let mut options = ScanOptions::new(root);
    options.policy = policy;
    if let Some(from) = &args.files_from {
        options.discover.only = Some(FileList::read(from, &options.root)?);
    }
    let report = scan(&options)?;
    for sink in &sinks {
        write_sink(sink, &report, &options.policy, &sarif)?;
    }
    report::human::print_diagnostics(&report);
    if let Some(list) = &options.discover.only
        && !list.is_empty()
        && report.skipped.get("missing") == Some(&list.len())
    {
        eprintln!(
            "git3-audit: note: none of the {} files in the --files-from list exists; paths are read relative to the scan root",
            list.len()
        );
    }
    let all_gone = report
        .baseline
        .is_some_and(|b| b.entries > 0 && b.fixed == b.entries);
    if all_gone && !report.findings.is_empty() {
        eprintln!(
            "git3-audit: warning: no entry of the baseline matches a finding; was it written for another folder?"
        );
    }
    let failed =
        report.denied_ignores > 0 || report.findings.iter().any(|f| fail_on.fails(f.severity));
    Ok(if failed { Exit::Findings } else { Exit::Clean })
}

/// Merge flags and config; print warnings about the config.
fn resolve(select: &SelectArgs, over: Overrides) -> Result<Policy, Error> {
    let source = match (&select.config, select.no_config) {
        (Some(p), _) => ConfigSource::File(p.clone()),
        (None, true) => ConfigSource::None,
        (None, false) => ConfigSource::Discover,
    };
    let over = Overrides {
        min_confidence: select.min_confidence,
        no_inline_ignores: select.no_inline_ignores,
        ..over
    };
    let (policy, warnings) = Policy::resolve(&select.path, &source, &over, rules::RULES)?;
    for w in warnings {
        eprintln!("git3-audit: warning: {}", report::text::log(&w));
    }
    Ok(policy)
}

fn run_baseline(args: BaselineArgs) -> Result<Exit, Error> {
    let path = args
        .output
        .unwrap_or_else(|| args.select.path.join(BASELINE_FILE));
    // Only a baseline is overwritten, never another file.
    let old = match Baseline::load(&path) {
        Ok(b) => Some(b),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => None,
        Err(Error::Usage(e)) => {
            return Err(Error::Usage(format!(
                "{e}; not overwritten, delete the file or choose another with --output"
            )));
        }
        Err(e) => return Err(e),
    };
    let mut options = ScanOptions::new(&args.select.path);
    options.policy = resolve(&args.select, Overrides::default())?;
    let report = scan(&options)?;
    report::human::print_diagnostics(&report);
    let new = Baseline::new(&report.findings);
    std::fs::write(&path, new.render()).map_err(|source| Error::Write {
        path: path.clone(),
        source,
    })?;
    let n = new.entries().len();
    let mut out = format!(
        "wrote {n} finding{} to {}",
        if n == 1 { "" } else { "s" },
        path.display()
    );
    if let Some(old) = old {
        let (added, removed) = (new.count_missing_in(&old), old.count_missing_in(&new));
        out.push_str(&format!(" ({added} added, {removed} removed)"));
    }
    if report.below_confidence > 0 {
        out.push_str(&format!(
            "\nnot in it: {} below min-confidence",
            report.below_confidence
        ));
    }
    print_stdout(&format!("{}\n", report::text::log(&out)))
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
