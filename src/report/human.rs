//! Human-readable report: rustc-style snippets (annotate-snippets), then a
//! summary and coverage footer so a clean result is never silent about what
//! was not read (arch §7).

use std::fmt::Write as _;
use std::io::Write as _;

use annotate_snippets::{AnnotationKind, Group, Level, Renderer, Snippet};

use super::{by_severity, github, join, text};
use crate::ScanReport;
use crate::rules::{self, Finding, Severity};

/// Print to stdout; colour follows `NO_COLOR`, `CLICOLOR_FORCE` and TTY
/// detection (anstream). `token`: keep GitHub's runner from reading commands
/// in the quoted lines (see [`github::stopped`]).
pub fn print(report: &ScanReport, token: Option<&str>) -> std::io::Result<()> {
    let mut body = render(report, true);
    if let Some(token) = token {
        body = github::stopped(&body, token);
    }
    let mut out = anstream::stdout();
    out.write_all(body.as_bytes())?;
    out.flush()
}

/// Diagnostics to stderr, one line each.
pub fn print_diagnostics(report: &ScanReport) {
    for line in diagnostics(report) {
        eprintln!("{line}");
    }
}

pub(super) fn diagnostics(report: &ScanReport) -> impl Iterator<Item = String> {
    report.diagnostics.iter().map(|d| {
        let (path, message) = (text::one_line(&d.path), text::one_line(&d.message));
        let sep = if path.is_empty() { "" } else { ": " };
        text::log(&format!("{}[{}]: {path}{sep}{message}", d.level(), d.code))
    })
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
        .path(text::one_line(&f.path))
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
            r.message,
            text::one_line(&r.path),
            r.start.line,
            r.start.column
        )));
    }
    // A file such as `HEAD` cannot hold a comment.
    let tree = rules::find(rules::RULES, f.code).is_some_and(|r| r.meta().reads_tree());
    let ignore = if tree {
        "an `[[ignore]]` entry in `.git3-audit.toml`".to_string()
    } else {
        format!("`# git3-audit: ignore[{}] <reason>`", f.code)
    };
    group = group.element(Level::NOTE.message(format!(
        "confidence {}, change {}; see `git3-audit explain {}`; to ignore: {ignore}",
        f.confidence,
        f.status.as_str(),
        f.code,
    )));
    vec![group]
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Counts and coverage. Only numbers and our own words: the GitHub report
/// puts it into Markdown.
pub fn footer(report: &ScanReport) -> String {
    let n = report.findings.len();
    let noun = if n == 1 { "finding" } else { "findings" };
    let mut out = format!("{n} {noun}");
    if n > 0 {
        let _ = write!(out, " ({})", by_severity(report.findings.iter()));
    }
    out.push('\n');
    let s = report.suppressed;
    if s.total() > 0 {
        let _ = write!(
            out,
            "suppressed: {} (config {}, inline {}",
            s.total(),
            s.config,
            s.inline
        );
        if report.baseline.is_some() {
            let _ = write!(out, ", baseline {}", s.baseline);
        }
        out.push_str(")\n");
    }
    if let Some(b) = report.baseline.filter(|b| b.fixed > 0) {
        let _ = writeln!(
            out,
            "baseline: {} of {} entries no longer match a finding (fixed, or the line changed); write it again with `git3-audit baseline`",
            b.fixed, b.entries
        );
    }
    if report.denied_ignores > 0 {
        let _ = writeln!(
            out,
            "failed: {} without rule IDs, not allowed by --deny-blanket-ignores (see the errors on stderr)",
            count(report.denied_ignores, "ignore comment")
        );
    }
    if let Some(n) = report.unused_ignores {
        let hint = if n > 0 {
            " (see the warnings on stderr)"
        } else {
            ""
        };
        let _ = writeln!(out, "unused ignores: {n}{hint}");
    }
    if report.below_confidence > 0 {
        let _ = writeln!(
            out,
            "below min-confidence: {} (show with --min-confidence low)",
            report.below_confidence
        );
    }
    let (off, notes) = (&report.off_by_default, &report.note_by_default);
    if report.rules_off + notes.len() > 0 {
        let _ = write!(out, "rules: {} run", report.rules_run);
        if !notes.is_empty() {
            let _ = write!(out, " (only notes by default: {})", notes.join(", "));
        }
        let by_config = report.rules_off - off.len();
        if by_config > 0 {
            let _ = write!(out, ", {by_config} off in the config");
        }
        if !off.is_empty() {
            let _ = write!(out, ", {} off by default ({})", off.len(), off.join(", "));
        }
        out.push('\n');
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
            "0 findings does not mean ready for Git 3.0: only known patterns in the files above are checked, so also run your tests with Git 3.0 defaults: git3-audit simulate -- <your test command>\n",
        );
    }
    out
}
