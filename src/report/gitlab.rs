//! GitLab Code Quality report (arch §7): one JSON array with an object per
//! finding.
//!
//! GitLab stops reading at the first object that does not fit its schema and
//! says nothing about it, and it keeps one finding per fingerprint. So every
//! field is always there and every fingerprint is unique:
//! <https://gitlab.com/gitlab-org/gitlab/-/blob/master/lib/gitlab/ci/parsers/codequality/code_climate.rb>
//! and `reports/codequality_reports.rb` next to it, read on 2026-12-23.
//!
//! Suppressed findings are left out: the format has no field for them.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Serialize;

use super::{clip, markdown, sentence};
use crate::ScanReport;
use crate::rules::{Finding, Severity};

/// Longest message (UTF-16 units) before escaping. GitLab documents no limit;
/// this keeps repository text from filling the page.
const MESSAGE_MAX: usize = 1024;
/// Related places named in a description.
const RELATED_MAX: usize = 3;

#[derive(Serialize)]
struct Issue<'a> {
    description: String,
    check_name: &'a str,
    fingerprint: String,
    severity: &'static str,
    location: Location,
}

#[derive(Serialize)]
struct Location {
    path: String,
    lines: Lines,
}

#[derive(Serialize)]
struct Lines {
    begin: u32,
}

/// `prefix`: scan root relative to the repository root, empty or ending in
/// `/`.
pub fn render(report: &ScanReport, prefix: &str) -> String {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let issues: Vec<Issue> = report
        .findings
        .iter()
        .map(|f| {
            let n = seen.entry(&f.fingerprint).or_default();
            let fingerprint = fingerprint(&f.fingerprint, prefix, *n);
            *n += 1;
            Issue {
                description: description(f, prefix),
                check_name: f.code,
                fingerprint,
                severity: match f.severity {
                    Severity::Error => "major",
                    Severity::Warning => "minor",
                    Severity::Note => "info",
                },
                location: Location {
                    path: format!("{prefix}{}", f.path),
                    lines: Lines {
                        begin: f.start.line,
                    },
                },
            }
        })
        .collect();
    let mut out = serde_json::to_string_pretty(&issues).expect("report serialises");
    out.push('\n');
    out
}

/// The finding's own fingerprint covers the path from the scan root. GitLab
/// merges the reports of all jobs, so scans of two folders with equal files
/// need the folder in it too. `n`: earlier findings with the same one, which
/// takes file names that differ only in bytes that are not UTF-8.
fn fingerprint(own: &str, prefix: &str, n: usize) -> String {
    if prefix.is_empty() && n == 0 {
        return own.to_string();
    }
    let mut h = blake3::Hasher::new();
    for part in ["gitlab-v1", prefix, own, &n.to_string()] {
        h.update(part.as_bytes());
        h.update(b"\0");
    }
    h.finalize().as_bytes()[..16]
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// The rule, what is wrong, the fix and where it started, on one line. The
/// rule is in the text because the merge request does not show `check_name`.
///
/// GitLab shows this as plain text in one place and as Markdown in another,
/// so repository text stands in code spans, which can be read in both.
fn description(f: &Finding, prefix: &str) -> String {
    let text = |s: &str| markdown::message(&clip(&sentence(s), MESSAGE_MAX));
    let mut out = format!("{}: {}", f.code, text(&f.message));
    if let Some(fix) = f.fix.as_ref().or(f.also.first()) {
        let _ = write!(out, " Fix ({}): {}", fix.works_on(), text(fix.text));
    }
    for r in f.related.iter().take(RELATED_MAX) {
        let place = format!("{prefix}{}:{}", r.path, r.start.line);
        let _ = write!(
            out,
            " Related: {} ({}).",
            markdown::message(&clip(&r.message, MESSAGE_MAX)),
            markdown::code(&place)
        );
    }
    // The merge request widget replaces or removes `%{name}`.
    out.replace("%{", "%\\u{7b}")
}

#[cfg(test)]
mod tests;
