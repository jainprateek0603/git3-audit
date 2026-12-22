//! GitHub Actions report (arch §7): the text report for the step log, one
//! annotation per finding within the runner's limits, and a step summary.
//!
//! Repository text is untrusted (T6, T7). In the log it stands between
//! `::stop-commands::<token>` and `::<token>::`, so the runner reads nothing
//! in it. Annotations are commands themselves; their fields are escaped.

use std::cmp::Reverse;
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::Path;

use super::{human, markdown, sentence, text};
use crate::rules::{Finding, Severity, doc};
use crate::{Error, ScanReport};

/// Annotations the runner keeps per step for each of error, warning and
/// notice; it drops the rest without a word. Not in GitHub's documentation:
/// `_maxCountPerIssueType` in
/// <https://github.com/actions/runner/blob/main/src/Runner.Worker/ExecutionContext.cs>,
/// read on 2026-12-23.
const PER_LEVEL: usize = 10;
/// The runner cuts a message here (`_maxIssueMessageLength`, same file). It
/// counts UTF-16 units.
const MESSAGE_MAX: usize = 4096;
/// Our cut for the finding's own message, so that the fix still fits.
const FINDING_MAX: usize = 2048;
/// GitHub drops a step's whole summary above 1 MiB:
/// <https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-commands>.
/// A little less, because hiding secrets can make the text longer.
pub const SUMMARY_MAX: usize = 1_000_000;
/// Room kept for the line about findings that did not fit.
const REST_MAX: usize = 300;

/// A token that text from the repository cannot contain.
pub fn token() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| Error::Internal(format!("no random token: {e}")))?;
    Ok(bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// `body` as plain log text: the runner runs no command in it.
pub fn stopped(body: &str, token: &str) -> String {
    let end = if body.ends_with('\n') { "" } else { "\n" };
    format!("::stop-commands::{token}\n{body}{end}::{token}::\n")
}

/// The step summary, and how many findings it lists.
#[derive(Debug)]
pub struct Summary {
    pub text: String,
    pub listed: usize,
}

/// Text report, then annotations. `prefix`: scan root relative to the
/// repository root, empty or ending in `/`. `summary`: the one that will be
/// written, if any.
pub fn render(report: &ScanReport, prefix: &str, summary: Option<&Summary>, token: &str) -> String {
    let mut out = stopped(&human::render(report, false), token);
    let (shown, hidden) = pick(&report.findings);
    for f in shown {
        out.push_str(&annotation(f, prefix));
    }
    if !hidden.is_empty() {
        let total = report.findings.len();
        let rest = match summary {
            Some(s) if s.listed == total => "The step summary lists all findings.".into(),
            Some(s) => format!(
                "The step summary lists the {} most severe, the log of this step all.",
                s.listed
            ),
            None => "The log of this step lists all findings.".to_string(),
        };
        let _ = writeln!(
            out,
            "::notice title=git3-audit::{}",
            data(&format!(
                "{} of {total} findings have no annotation ({}): GitHub keeps {PER_LEVEL} per level and step. {rest}",
                hidden.len(),
                super::by_severity(hidden.iter().copied()),
            ))
        );
    }
    out
}

/// Most severe first, then most confident, then report order.
fn ranked(findings: &[Finding]) -> Vec<&Finding> {
    let mut all: Vec<&Finding> = findings.iter().collect();
    all.sort_by_key(|f| (Reverse(f.severity), Reverse(f.confidence)));
    all
}

/// Findings to annotate, and the others. When there are others, the line that
/// says so takes one of the notices.
fn pick(findings: &[Finding]) -> (Vec<&Finding>, Vec<&Finding>) {
    let split = |notices: usize| {
        let mut left = [PER_LEVEL, PER_LEVEL, notices];
        ranked(findings).into_iter().partition(|f| {
            let n = &mut left[match f.severity {
                Severity::Error => 0,
                Severity::Warning => 1,
                Severity::Note => 2,
            }];
            let fits = *n > 0;
            *n = n.saturating_sub(1);
            fits
        })
    };
    let (shown, hidden): (Vec<_>, Vec<_>) = split(PER_LEVEL);
    if hidden.is_empty() {
        (shown, hidden)
    } else {
        split(PER_LEVEL - 1)
    }
}

fn annotation(f: &Finding, prefix: &str) -> String {
    let command = match f.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Note => "notice",
    };
    let mut out = format!(
        "::{command} file={},line={},endLine={}",
        property(&format!("{prefix}{}", f.path)),
        f.start.line,
        f.end.line
    );
    // GitHub takes columns only for a single line.
    if f.start.line == f.end.line {
        let _ = write!(out, ",col={},endColumn={}", f.start.column, f.end.column);
    }
    let _ = writeln!(
        out,
        ",title={}::{}",
        property(&format!("{}: {}", f.code, f.title)),
        data(&message(f, prefix))
    );
    out
}

/// What is wrong, the fix, where it started, the rule's page; a line each.
fn message(f: &Finding, prefix: &str) -> String {
    let mut out = clip(&sentence(&text::one_line(&f.message)), FINDING_MAX);
    if let Some(fix) = f.fix.as_ref().or(f.also.first()) {
        let _ = write!(out, "\nFix ({}): {}", fix.works_on(), sentence(fix.text));
    }
    let _ = write!(out, "\nDetails: {}", doc::url(f.code));
    for r in &f.related {
        let _ = write!(
            out,
            "\nRelated: {} ({}:{}).",
            text::one_line(&r.message),
            text::one_line(&format!("{prefix}{}", r.path)),
            r.start.line
        );
    }
    clip(&out, MESSAGE_MAX)
}

/// At most `max` UTF-16 units, with `…` where it was cut.
fn clip(s: &str, max: usize) -> String {
    if s.encode_utf16().count() <= max {
        return s.to_string();
    }
    let mut left = max - 1;
    let mut out: String = s
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    out.push('…');
    out
}

/// `escapeData` of GitHub's toolkit.
fn data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// `escapeProperty` of GitHub's toolkit.
fn property(s: &str) -> String {
    data(s).replace(':', "%3A").replace(',', "%2C")
}

/// Markdown for `$GITHUB_STEP_SUMMARY` in at most `max` bytes: counts, all
/// findings that fit, coverage. `None` when not even the frame fits.
pub fn summary(report: &ScanReport, prefix: &str, max: usize) -> Option<Summary> {
    // The first line breaks away from what another tool wrote before.
    let mut out = String::from("\n## git3-audit: Git 3.0 readiness\n\n");
    // The footer holds only counts and our own words.
    let coverage = format!("\n```text\n{}```\n", human::footer(report));
    let total = report.findings.len();
    let ranked = ranked(&report.findings);
    if total > 0 {
        out.push_str("| Level | Rule | Where | What breaks, and the fix |\n|---|---|---|---|\n");
    }
    // The runner on Windows rewrites `\n` as two bytes.
    let size = |s: &str| s.len() + s.matches('\n').count();
    let mut used = size(&out) + size(&coverage) + REST_MAX;
    if used > max {
        return None;
    }
    let mut listed = 0;
    for f in &ranked {
        let row = row(f, prefix);
        if used + size(&row) > max {
            break;
        }
        used += size(&row);
        out.push_str(&row);
        listed += 1;
    }
    if listed < total {
        let _ = writeln!(
            out,
            "\n**{} more findings are not listed here** ({}): the summary of a step has a size limit. The log of the step lists all.",
            total - listed,
            super::by_severity(ranked[listed..].iter().copied())
        );
    }
    out.push_str(&coverage);
    Some(Summary { text: out, listed })
}

fn row(f: &Finding, prefix: &str) -> String {
    let mut what = markdown::message(&clip(&sentence(&f.message), FINDING_MAX));
    if let Some(fix) = f.fix.as_ref().or(f.also.first()) {
        let _ = write!(
            what,
            "<br>Fix ({}): {}",
            fix.works_on(),
            markdown::message(&sentence(fix.text))
        );
    }
    let place = format!("{prefix}{}:{}:{}", f.path, f.start.line, f.start.column);
    format!(
        "| {} | [{}]({}) | {} | {what} |\n",
        f.severity,
        f.code,
        doc::url(f.code),
        markdown::code(&place)
    )
}

/// Bytes left for us in the step's summary file.
pub fn summary_room(file: &Path) -> usize {
    let used = std::fs::metadata(file).map_or(0, |m| m.len());
    SUMMARY_MAX.saturating_sub(usize::try_from(used).unwrap_or(usize::MAX))
}

/// Append: other commands of the step may have written to the file.
pub fn append(file: &Path, text: &str) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
mod tests;
