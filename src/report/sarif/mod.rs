//! SARIF 2.1.0 report for GitHub code scanning and other viewers (arch §7).
//!
//! Hand-written structs (ADR-07): only the properties we fill, in a fixed
//! order, so equal input gives byte-identical output. Checked in tests against
//! the official schema in `tests/sarif/`.
//!
//! Suppressed findings are left out unless asked for: GitHub ignores
//! `suppressions` and would open an alert for each of them.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;

use serde::Serialize;

use super::sentence;
use crate::ScanReport;
use crate::config::Policy;
use crate::engine::{FileDiag, SuppressedBy, SuppressedFinding};
use crate::rules::{Confidence, Finding, RULES_SNAPSHOT, Rule, RuleMeta, Severity, doc};
use crate::source::Pos;

const SCHEMA: &str = "https://json.schemastore.org/sarif-2.1.0.json";
/// Name of the repository root in URIs.
const ROOT: &str = "%SRCROOT%";
/// Key of our fingerprint. GitHub reads only `primaryLocationLineHash`, which
/// its upload action adds when it is missing.
const FINGERPRINT: &str = "git3-audit/v1";
/// Characters GitHub allows in a rule description.
const DESCRIPTION_MAX: usize = 1024;
/// GitHub keeps this many locations per result.
const RELATED_MAX: usize = 100;
/// Results GitHub displays per run, most severe first.
const SHOWN_MAX: usize = 5_000;
/// File diagnostics listed one by one (no documented limit; bounds the size).
const DIAGNOSTICS_MAX: usize = 1_000;

/// What GitHub rejects an upload for. Other documented limits (20 runs,
/// 25,000 rules, 20 tags per rule) cannot be reached.
#[derive(Debug, Clone, Copy)]
struct Limits {
    results: usize,
    gzip_bytes: usize,
}

/// Documented on 2026-12-22: 25,000 results per run and 10 MB as gzip, at
/// <https://docs.github.com/en/code-security/reference/code-scanning/sarif-files/sarif-support>.
/// The size leaves 10% for the fingerprints the upload action adds.
const GITHUB: Limits = Limits {
    results: 25_000,
    gzip_bytes: 9_000_000,
};

/// Settings of the SARIF sink.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// `--sarif-category`: keeps several uploads for one commit apart.
    pub category: Option<String>,
    /// `--sarif-suppressed`: also write suppressed findings.
    pub suppressed: bool,
    /// Scan root relative to the repository root: empty or ending in `/`.
    pub prefix: String,
}

/// The file, and what the user must know about it.
#[derive(Debug)]
pub struct Rendered {
    pub text: String,
    /// Results were dropped, or GitHub will not show all of them.
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
struct Log<'a> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    version: &'static str,
    runs: [Run<'a>; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Run<'a> {
    tool: Tool<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    automation_details: Option<AutomationDetails>,
    invocations: [Invocation; 1],
    original_uri_base_ids: BTreeMap<&'static str, UriBase>,
    column_kind: &'static str,
    results: Vec<SResult<'a>>,
    properties: RunProperties<'a>,
}

#[derive(Serialize)]
struct Tool<'a> {
    driver: &'a Driver<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Driver<'a> {
    name: &'static str,
    semantic_version: &'static str,
    information_uri: &'static str,
    rules: Vec<SRule<'a>>,
    properties: DriverProperties,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DriverProperties {
    git_next: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    breaking_changes_blob: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SRule<'a> {
    id: &'a str,
    name: &'a str,
    short_description: Text,
    full_description: Text,
    help_uri: String,
    help: Help,
    default_configuration: Configuration,
    properties: RuleProperties,
}

#[derive(Serialize)]
struct Text {
    text: String,
}

#[derive(Serialize)]
struct Help {
    text: String,
    markdown: String,
}

#[derive(Serialize)]
struct Configuration {
    level: Severity,
}

#[derive(Serialize)]
struct RuleProperties {
    tags: [String; 3],
    precision: Confidence,
    #[serde(rename = "problem.severity")]
    problem_severity: &'static str,
}

#[derive(Serialize)]
struct AutomationDetails {
    id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Invocation {
    execution_successful: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_execution_notifications: Vec<Notification>,
}

#[derive(Serialize)]
struct Notification {
    descriptor: Descriptor,
    level: Severity,
    message: Text,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    locations: Vec<Location>,
}

#[derive(Serialize)]
struct Descriptor {
    id: &'static str,
}

/// No `uri`: it would be an absolute path of the scanning machine.
#[derive(Serialize)]
struct UriBase {
    description: Text,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunProperties<'a> {
    files_scanned: usize,
    partly_parsed: usize,
    rules_off: usize,
    rules_off_by_default: &'a [String],
    below_confidence: usize,
    suppressed_config: usize,
    suppressed_inline: usize,
    suppressed_baseline: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline_fixed: Option<usize>,
    dropped_results: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SResult<'a> {
    rule_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule_index: Option<usize>,
    level: Severity,
    message: Text,
    locations: [Location; 1],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    related_locations: Vec<Location>,
    partial_fingerprints: BTreeMap<&'static str, &'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suppressions: Option<[Suppression<'a>; 1]>,
    properties: ResultProperties,
}

#[derive(Serialize)]
struct Suppression<'a> {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    justification: Option<&'a str>,
}

#[derive(Serialize)]
struct ResultProperties {
    confidence: Confidence,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<usize>,
    physical_location: PhysicalLocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<Text>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PhysicalLocation {
    artifact_location: ArtifactLocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<Region>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArtifactLocation {
    uri: String,
    uri_base_id: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Region {
    start_line: u32,
    start_column: u32,
    end_line: u32,
    /// Column after the last character.
    end_column: u32,
}

/// One result to write: a finding, and why it is suppressed if it is.
#[derive(Clone, Copy)]
struct Row<'a> {
    finding: &'a Finding,
    suppressed: Option<&'a SuppressedFinding>,
}

/// Pretty-printed SARIF with a trailing newline, within GitHub's limits.
/// `rules` is the full rule set; the ones `policy` turns off are not listed.
pub fn render(
    report: &ScanReport,
    policy: &Policy,
    rules: &[&dyn Rule],
    options: &Options,
) -> Rendered {
    render_within(report, policy, rules, options, GITHUB)
}

fn render_within(
    report: &ScanReport,
    policy: &Policy,
    rules: &[&dyn Rule],
    options: &Options,
    limits: Limits,
) -> Rendered {
    let driver = driver(rules, policy);
    let rows = rows(report, options.suppressed);
    // Row numbers from the first to keep to the first to drop.
    let mut rank: Vec<usize> = (0..rows.len()).collect();
    rank.sort_by_key(|&i| {
        let f = rows[i].finding;
        (
            rows[i].suppressed.is_some(),
            Reverse(f.severity),
            Reverse(f.confidence),
        )
    });
    let mut keep = rows.len().min(limits.results);
    let mut too_big = false;
    loop {
        let mut warnings = Vec::new();
        if keep < rows.len() {
            let why = if too_big {
                "10 MB per gzip-compressed file".to_string()
            } else {
                format!("{} results per run", limits.results)
            };
            warnings.push(dropped_text(&rows, &rank[keep..], &why));
        }
        if keep > SHOWN_MAX {
            warnings.push(format!(
                "{keep} results: GitHub code scanning shows only the {SHOWN_MAX} most severe"
            ));
        }
        let mut kept = rank[..keep].to_vec();
        kept.sort_unstable();
        let log = Log {
            schema: SCHEMA,
            version: "2.1.0",
            runs: [Run {
                tool: Tool { driver: &driver },
                automation_details: options.category.as_deref().map(|c| AutomationDetails {
                    // `category/run-id`: without the slash GitHub sees no category.
                    id: format!("{}/", c.trim_end_matches('/')),
                }),
                invocations: [Invocation {
                    execution_successful: true,
                    tool_execution_notifications: notifications(report, &warnings, &options.prefix),
                }],
                original_uri_base_ids: BTreeMap::from([(
                    ROOT,
                    UriBase {
                        description: Text {
                            text: "Root of the scanned repository".into(),
                        },
                    },
                )]),
                column_kind: "unicodeCodePoints",
                results: kept
                    .iter()
                    .map(|&i| result(rows[i], &driver.rules, &options.prefix))
                    .collect(),
                properties: RunProperties {
                    files_scanned: report.files_scanned,
                    partly_parsed: report.partly_parsed,
                    rules_off: report.rules_off,
                    rules_off_by_default: &report.off_by_default,
                    below_confidence: report.below_confidence,
                    suppressed_config: report.suppressed.config,
                    suppressed_inline: report.suppressed.inline,
                    suppressed_baseline: report.suppressed.baseline,
                    baseline_fixed: report.baseline.map(|b| b.fixed),
                    dropped_results: rows.len() - keep,
                },
            }],
        };
        let mut text = serde_json::to_string_pretty(&log).expect("report serialises");
        text.push('\n');
        // Trial compression only when the plain file is over the limit.
        let size = if text.len() <= limits.gzip_bytes {
            text.len()
        } else {
            gzip_len(text.as_bytes())
        };
        if size <= limits.gzip_bytes || keep == 0 {
            return Rendered { text, warnings };
        }
        too_big = true;
        // Results compress about evenly; aim 5% lower so that few rounds do.
        let fits = keep as f64 * limits.gzip_bytes as f64 / size as f64 * 0.95;
        keep = (fits as usize).min(keep - 1);
    }
}

/// Findings, and suppressed ones if asked for, in report order.
fn rows(report: &ScanReport, suppressed: bool) -> Vec<Row<'_>> {
    let mut rows: Vec<Row<'_>> = report
        .findings
        .iter()
        .map(|finding| Row {
            finding,
            suppressed: None,
        })
        .collect();
    if suppressed {
        rows.extend(report.suppressed_findings.iter().map(|s| Row {
            finding: &s.finding,
            suppressed: Some(s),
        }));
        rows.sort_by(|a, b| a.finding.sort_key().cmp(&b.finding.sort_key()));
    }
    rows
}

fn dropped_text(rows: &[Row<'_>], dropped: &[usize], why: &str) -> String {
    let count = |s: Severity| {
        dropped
            .iter()
            .filter(|&&i| rows[i].suppressed.is_none() && rows[i].finding.severity == s)
            .count()
    };
    let suppressed = dropped
        .iter()
        .filter(|&&i| rows[i].suppressed.is_some())
        .count();
    let parts: Vec<String> = [
        (count(Severity::Error), "error"),
        (count(Severity::Warning), "warning"),
        (count(Severity::Note), "note"),
        (suppressed, "suppressed"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    format!(
        "{} of {} results are not in this SARIF file ({}): GitHub code scanning accepts at most {why}, so the least severe were dropped; the human and JSON reports list all findings",
        dropped.len(),
        rows.len(),
        parts.join(", ")
    )
}

fn notifications(report: &ScanReport, warnings: &[String], prefix: &str) -> Vec<Notification> {
    let plain = |id, level, text| Notification {
        descriptor: Descriptor { id },
        level,
        message: Text { text },
        locations: Vec::new(),
    };
    let mut out: Vec<Notification> = warnings
        .iter()
        .map(|w| plain("github-limits", Severity::Warning, w.clone()))
        .collect();
    // Errors first: they must not fall off the end of a long list.
    let mut diags: Vec<&FileDiag> = report.diagnostics.iter().collect();
    diags.sort_by_key(|d| Reverse(d.level()));
    out.extend(diags.iter().take(DIAGNOSTICS_MAX).map(|d| {
        Notification {
            descriptor: Descriptor { id: d.code },
            level: d.level(),
            message: Text {
                text: escape_links(&d.message),
            },
            locations: (!d.path.is_empty())
                .then(|| Location {
                    id: None,
                    physical_location: PhysicalLocation {
                        artifact_location: artifact(prefix, &d.path),
                        region: None,
                    },
                    message: None,
                })
                .into_iter()
                .collect(),
        }
    }));
    if diags.len() > DIAGNOSTICS_MAX {
        out.push(plain(
            "more-diagnostics",
            Severity::Note,
            format!("{} more on stderr", diags.len() - DIAGNOSTICS_MAX),
        ));
    }
    out
}

fn driver<'a>(rules: &[&'a dyn Rule], policy: &Policy) -> Driver<'a> {
    Driver {
        name: env!("CARGO_PKG_NAME"),
        semantic_version: env!("CARGO_PKG_VERSION"),
        information_uri: env!("CARGO_PKG_REPOSITORY"),
        rules: rules
            .iter()
            .map(|r| r.meta())
            .filter(|m| !policy.is_off(m))
            .map(|m| rule(m, policy))
            .collect(),
        properties: DriverProperties {
            git_next: RULES_SNAPSHOT.git_next,
            breaking_changes_blob: RULES_SNAPSHOT.breaking_changes_blob,
        },
    }
}

fn rule<'a>(m: &'a RuleMeta, policy: &Policy) -> SRule<'a> {
    let level = policy.severity(m, None);
    SRule {
        id: m.code,
        name: m.slug,
        short_description: Text {
            text: truncate(m.title, DESCRIPTION_MAX),
        },
        full_description: Text {
            text: truncate(&format!("{} {}", m.change.text, m.explain), DESCRIPTION_MAX),
        },
        help_uri: doc::url(m.code),
        help: Help {
            text: help_text(m),
            markdown: doc::page(m),
        },
        default_configuration: Configuration { level },
        properties: RuleProperties {
            tags: [
                "git3".into(),
                m.category().title().to_lowercase().replace(' ', "-"),
                m.status.as_str().into(),
            ],
            precision: m.confidence,
            problem_severity: match level {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Note => "recommendation",
            },
        },
    }
}

/// The rule's page without headings and examples, for viewers that do not
/// render Markdown.
fn help_text(m: &RuleMeta) -> String {
    let mut out = format!(
        "Finds: {}.\n\nChange in Git 3.0: {} See {}\n\n{}\n\nFixes:\n",
        m.title, m.change.text, m.change.url, m.explain
    );
    for f in m.fixes {
        let _ = writeln!(out, "- {}: {}", f.works_on(), f.text);
    }
    if m.reads_tree() {
        return out;
    }
    let _ = write!(
        out,
        "\nTo ignore one line, end it with the comment `git3-audit: ignore[{}] <reason>`.",
        m.code
    );
    out
}

/// At most `max` characters, cut at a word with `…`.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max - 1).collect();
    let cut = head.rfind(char::is_whitespace).unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end())
}

fn result<'a>(row: Row<'a>, rules: &[SRule<'_>], prefix: &str) -> SResult<'a> {
    let f = row.finding;
    SResult {
        rule_id: f.code,
        rule_index: rules.iter().position(|r| r.id == f.code),
        level: f.severity,
        message: Text { text: message(f) },
        locations: [Location {
            id: None,
            physical_location: physical(prefix, &f.path, f.start, f.end),
            message: None,
        }],
        related_locations: f
            .related
            .iter()
            .take(RELATED_MAX)
            .enumerate()
            .map(|(i, r)| Location {
                id: Some(i + 1),
                physical_location: physical(prefix, &r.path, r.start, r.end),
                message: Some(Text {
                    text: escape_links(&r.message),
                }),
            })
            .collect(),
        partial_fingerprints: BTreeMap::from([(FINGERPRINT, f.fingerprint.as_str())]),
        suppressions: row.suppressed.map(|s| {
            [Suppression {
                kind: match s.by {
                    SuppressedBy::Config | SuppressedBy::Baseline => "external",
                    SuppressedBy::Inline => "inSource",
                },
                justification: match s.by {
                    SuppressedBy::Baseline => Some("known finding, listed in the baseline"),
                    _ => s.reason.as_deref(),
                },
            }]
        }),
        properties: ResultProperties {
            confidence: f.confidence,
        },
    }
}

/// What is wrong, the fix, and links to the related locations by `id`.
/// GitHub links a related location only when the message refers to it.
///
/// Braces stay single, although the standard wants `{{`: no result has
/// `arguments`, and GitHub does not document that it would undo the escape.
fn message(f: &Finding) -> String {
    let mut out = sentence(&escape_links(&f.message));
    if let Some(fix) = f.fix.as_ref().or(f.also.first()) {
        let _ = write!(
            out,
            " Fix ({}): {}",
            fix.works_on(),
            sentence(&escape_links(fix.text))
        );
    }
    for (i, r) in f.related.iter().take(RELATED_MAX).enumerate() {
        let text = r
            .message
            .replace('\\', "\\\\")
            .replace('[', "\\[")
            .replace(']', "\\]");
        let _ = write!(out, " Related: [{text}]({}).", i + 1);
    }
    out
}

/// Text from the scanned repository must not become a link: `[a](b)` is one
/// even in plain text messages.
fn escape_links(s: &str) -> String {
    if s.contains("](") {
        s.replace('[', "\\[").replace(']', "\\]")
    } else {
        s.to_string()
    }
}

fn physical(prefix: &str, path: &str, start: Pos, end: Pos) -> PhysicalLocation {
    PhysicalLocation {
        artifact_location: artifact(prefix, path),
        region: Some(Region {
            start_line: start.line,
            start_column: start.column,
            end_line: end.line,
            end_column: end.column,
        }),
    }
}

fn artifact(prefix: &str, path: &str) -> ArtifactLocation {
    ArtifactLocation {
        uri: format!("{}{}", encode(prefix), encode(path)),
        uri_base_id: ROOT,
    }
}

/// Percent-encode a `/`-separated path as a relative URI (RFC 3986). `:` is
/// encoded too: in the first segment it would end a scheme.
fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=@".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Size of `data` as gzip at the default level, which the upload action uses.
fn gzip_len(data: &[u8]) -> usize {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut gz = flate2::write::GzEncoder::new(Count(0), flate2::Compression::default());
    io::Write::write_all(&mut gz, data).expect("counting cannot fail");
    gz.finish().expect("counting cannot fail").0
}

#[cfg(test)]
mod tests;
