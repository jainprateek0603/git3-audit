//! Human-readable report: rustc-style snippets (annotate-snippets), then a
//! summary and coverage footer so a clean result is never silent about what
//! was not read (arch §7).

use std::fmt::Write as _;
use std::io::Write as _;

use annotate_snippets::{AnnotationKind, Group, Level, Renderer, Snippet};

use crate::ScanReport;
use crate::rules::{Finding, Severity};

/// Print to stdout; colour follows `NO_COLOR`, `CLICOLOR_FORCE` and TTY
/// detection (anstream).
pub fn print(report: &ScanReport) -> std::io::Result<()> {
    let mut out = anstream::stdout();
    out.write_all(render(report, true).as_bytes())?;
    out.flush()
}

/// Diagnostics to stderr, one line each.
pub fn print_diagnostics(report: &ScanReport) {
    for d in &report.diagnostics {
        eprintln!("note[{}]: {}: {}", d.code, d.path, d.message);
    }
}

/// The whole report. `styled`: ANSI colour codes (anstream strips them when
/// the terminal does not want them).
pub fn render(report: &ScanReport, styled: bool) -> String {
    let renderer = if styled {
        Renderer::styled()
    } else {
        Renderer::plain()
    };
    let mut out = String::new();
    for f in &report.findings {
        out.push_str(&renderer.render(&finding(f)));
        out.push_str("\n\n");
    }
    out.push_str(&footer(report));
    out
}

fn level(sev: Severity) -> Level<'static> {
    match sev {
        Severity::Error => Level::ERROR,
        Severity::Warning => Level::WARNING,
        Severity::Note => Level::NOTE,
    }
}

fn finding(f: &Finding) -> Vec<Group<'_>> {
    let snippet = Snippet::source(f.snippet.text.as_str())
        .line_start(f.snippet.line as usize)
        .path(f.path.as_str())
        .fold(true)
        .annotation(
            AnnotationKind::Primary
                .span(f.snippet.span.clone())
                .label(f.title),
        );
    let mut group = level(f.severity)
        .primary_title(f.message.as_str())
        .id(f.code)
        .element(snippet);
    let mut also = f.also.as_slice();
    if let Some(fix) = &f.fix {
        group =
            group.element(Level::HELP.message(format!("fix ({}): {}", fix.works_on(), fix.text)));
    } else if let Some((fix, rest)) = also.split_first() {
        also = rest;
        group = group.element(Level::HELP.message(format!(
            "fix (needs {}, above min_git_version): {}",
            fix.works_on(),
            fix.text
        )));
    }
    if !also.is_empty() {
        let list = join(also.iter().map(|x| format!("{} ({})", x.id, x.works_on())));
        group = group.element(Level::HELP.message(format!("other fixes: {list}")));
    }
    for r in &f.related {
        group = group.element(Level::NOTE.message(format!(
            "{}: {}:{}:{}",
            r.message, r.path, r.start.line, r.start.column
        )));
    }
    group = group.element(Level::NOTE.message(format!(
        "confidence {}, change {}; see `git3-audit explain {}`; to ignore: `# git3-audit: ignore[{}] <reason>`",
        f.confidence,
        f.status.as_str(),
        f.code,
        f.code
    )));
    vec![group]
}

/// Counts and coverage.
pub fn footer(report: &ScanReport) -> String {
    let n = report.findings.len();
    let noun = if n == 1 { "finding" } else { "findings" };
    let mut out = format!("{n} {noun}");
    if n > 0 {
        let by = [Severity::Error, Severity::Warning, Severity::Note]
            .iter()
            .filter_map(|s| {
                let c = report.findings.iter().filter(|f| f.severity == *s).count();
                let plural = if c == 1 { "" } else { "s" };
                (c > 0).then(|| format!("{c} {s}{plural}"))
            });
        let _ = write!(out, " ({})", join(by));
    }
    out.push('\n');
    let s = report.suppressed;
    if s.config + s.inline > 0 {
        let _ = writeln!(
            out,
            "suppressed: {} (config {}, inline {})",
            s.config + s.inline,
            s.config,
            s.inline
        );
    }
    if report.below_confidence > 0 {
        let _ = writeln!(
            out,
            "below min-confidence: {} (show with --min-confidence low)",
            report.below_confidence
        );
    }
    if report.rules_off > 0 {
        let _ = writeln!(
            out,
            "rules: {} run, {} off in the config",
            report.rules_run, report.rules_off
        );
    }
    let kinds = join(report.by_kind.iter().map(|(k, n)| format!("{k} {n}")));
    let files = if report.files_scanned == 1 {
        "file"
    } else {
        "files"
    };
    let _ = write!(out, "scanned {} {files}", report.files_scanned);
    if !kinds.is_empty() {
        let _ = write!(out, " ({kinds})");
    }
    out.push('\n');
    if report.git_calls > 0 {
        let _ = writeln!(
            out,
            "git calls: {} ({} parse-degraded, {} via a variable)",
            report.git_calls, report.git_calls_degraded, report.git_calls_dynamic
        );
    }
    if report.no_anchor > 0 {
        let _ = writeln!(out, "no git reference: {}", report.no_anchor);
    }
    if !report.skipped.is_empty() {
        let skipped = join(report.skipped.iter().map(|(k, n)| format!("{k} {n}")));
        let _ = writeln!(out, "not scanned: {skipped}");
    }
    if let Some(n) = report.by_kind.get("makefile") {
        let _ = writeln!(
            out,
            "partly scanned: makefile {n} (recipes are not analysed yet, only object IDs)"
        );
    }
    if report.partly_parsed > 0 {
        let _ = writeln!(
            out,
            "not fully parsed: {} (see the notes on stderr)",
            report.partly_parsed
        );
    }
    if report.lossy > 0 {
        let _ = writeln!(
            out,
            "{} file(s) not valid UTF-8: columns may be approximate",
            report.lossy
        );
    }
    if n == 0 {
        // V20: a clean static scan must not read as "ready".
        out.push_str(
            "0 findings does not mean ready for Git 3.0: only known patterns in the files above are checked, so also run your tests with Git 3.0 defaults\n",
        );
    }
    out
}

fn join(it: impl Iterator<Item = String>) -> String {
    it.collect::<Vec<_>>().join(", ")
}
