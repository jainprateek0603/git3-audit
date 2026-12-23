//! JSON report, `schema_version: 1` (arch §7). Field order and map order are
//! fixed, so equal input gives byte-identical output. The schema is published
//! as `docs/schema/report-v1.json` and frozen at 1.0.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::ScanReport;
use crate::rules::{Finding, FixTemplate, RULES_SNAPSHOT, Severity};
use crate::source::Pos;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Serialize)]
struct Report<'a> {
    schema_version: u32,
    tool: Tool,
    summary: Summary<'a>,
    findings: Vec<JFinding<'a>>,
    diagnostics: Vec<Diagnostic<'a>>,
}

#[derive(Serialize)]
struct Tool {
    name: &'static str,
    version: &'static str,
    rules_snapshot: Snapshot,
}

#[derive(Serialize)]
struct Snapshot {
    git_next: &'static str,
    breaking_changes_blob: Option<&'static str>,
}

#[derive(Serialize)]
struct Summary<'a> {
    findings: usize,
    by_severity: BTreeMap<&'static str, usize>,
    suppressed: Suppressed,
    baseline: Option<Baseline>,
    unused_ignores: Option<usize>,
    denied_ignores: usize,
    below_confidence: usize,
    rules_run: usize,
    rules_off: usize,
    rules_off_by_default: &'a [String],
    rules_note_by_default: &'a [String],
    files_scanned: usize,
    partly_parsed: usize,
    by_kind: &'a BTreeMap<&'static str, usize>,
    skipped: &'a BTreeMap<&'static str, usize>,
    no_git_reference: usize,
    lossy_utf8: usize,
    git_calls: usize,
    git_calls_degraded: usize,
    git_calls_dynamic: usize,
}

#[derive(Serialize)]
struct Suppressed {
    config: usize,
    inline: usize,
    baseline: usize,
}

#[derive(Serialize)]
struct Baseline {
    entries: usize,
    fixed: usize,
}

#[derive(Serialize)]
struct JPos {
    line: u32,
    column: u32,
}

impl From<Pos> for JPos {
    fn from(p: Pos) -> Self {
        JPos {
            line: p.line,
            column: p.column,
        }
    }
}

#[derive(Serialize)]
struct JFinding<'a> {
    code: &'a str,
    slug: &'a str,
    severity: Severity,
    confidence: crate::rules::Confidence,
    status: &'a str,
    path: &'a str,
    start: JPos,
    end: JPos,
    title: &'a str,
    message: &'a str,
    snippet: &'a str,
    fix: Option<Fix<'a>>,
    also: Vec<Fix<'a>>,
    related: Vec<JRelated<'a>>,
    fingerprint: &'a str,
}

#[derive(Serialize)]
struct Fix<'a> {
    id: &'a str,
    text: &'a str,
    replacement: Option<&'a str>,
    min_git: String,
}

impl<'a> From<&'a FixTemplate> for Fix<'a> {
    fn from(f: &'a FixTemplate) -> Self {
        Fix {
            id: f.id,
            text: f.text,
            replacement: f.replacement,
            min_git: f.min_git.to_string(),
        }
    }
}

#[derive(Serialize)]
struct JRelated<'a> {
    path: &'a str,
    start: JPos,
    message: &'a str,
}

#[derive(Serialize)]
struct Diagnostic<'a> {
    level: Severity,
    path: &'a str,
    code: &'a str,
    message: &'a str,
}

fn finding(f: &Finding) -> JFinding<'_> {
    JFinding {
        code: f.code,
        slug: f.slug,
        severity: f.severity,
        confidence: f.confidence,
        status: f.status.as_str(),
        path: &f.path,
        start: f.start.into(),
        end: f.end.into(),
        title: f.title,
        message: &f.message,
        snippet: &f.snippet.text,
        fix: f.fix.as_ref().map(Fix::from),
        also: f.also.iter().map(Fix::from).collect(),
        related: f
            .related
            .iter()
            .map(|r| JRelated {
                path: &r.path,
                start: r.start.into(),
                message: &r.message,
            })
            .collect(),
        fingerprint: &f.fingerprint,
    }
}

/// Pretty-printed JSON with a trailing newline.
pub fn render(report: &ScanReport) -> String {
    let mut by_severity = BTreeMap::new();
    for s in [Severity::Error, Severity::Warning, Severity::Note] {
        by_severity.insert(s.as_str(), 0);
    }
    for f in &report.findings {
        *by_severity.entry(f.severity.as_str()).or_default() += 1;
    }
    let doc = Report {
        schema_version: SCHEMA_VERSION,
        tool: Tool {
            name: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
            rules_snapshot: Snapshot {
                git_next: RULES_SNAPSHOT.git_next,
                breaking_changes_blob: RULES_SNAPSHOT.breaking_changes_blob,
            },
        },
        summary: Summary {
            findings: report.findings.len(),
            by_severity,
            suppressed: Suppressed {
                config: report.suppressed.config,
                inline: report.suppressed.inline,
                baseline: report.suppressed.baseline,
            },
            baseline: report.baseline.map(|b| Baseline {
                entries: b.entries,
                fixed: b.fixed,
            }),
            unused_ignores: report.unused_ignores,
            denied_ignores: report.denied_ignores,
            below_confidence: report.below_confidence,
            rules_run: report.rules_run,
            rules_off: report.rules_off,
            rules_off_by_default: &report.off_by_default,
            rules_note_by_default: &report.note_by_default,
            files_scanned: report.files_scanned,
            partly_parsed: report.partly_parsed,
            by_kind: &report.by_kind,
            skipped: &report.skipped,
            no_git_reference: report.no_anchor,
            lossy_utf8: report.lossy,
            git_calls: report.git_calls,
            git_calls_degraded: report.git_calls_degraded,
            git_calls_dynamic: report.git_calls_dynamic,
        },
        findings: report.findings.iter().map(finding).collect(),
        diagnostics: report
            .diagnostics
            .iter()
            .map(|d| Diagnostic {
                level: d.level(),
                path: &d.path,
                code: d.code,
                message: &d.message,
            })
            .collect(),
    };
    let mut s = serde_json::to_string_pretty(&doc).expect("report serialises");
    s.push('\n');
    s
}

/// Minimal JSON Schema check for the subset `docs/schema/report-v1.json`
/// uses: type, enum, required, properties, additionalProperties, items,
/// `$ref` to `#/$defs/…`, oneOf, and the fingerprint pattern.
#[cfg(test)]
pub(crate) fn validate(
    root: &serde_json::Value,
    schema: &serde_json::Value,
    v: &serde_json::Value,
    at: &str,
) -> Result<(), String> {
    use serde_json::Value;
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        let name = r
            .strip_prefix("#/$defs/")
            .ok_or(format!("{at}: bad $ref {r}"))?;
        return validate(root, &root["$defs"][name], v, at);
    }
    if let Some(alts) = schema.get("oneOf").and_then(Value::as_array) {
        let ok = alts
            .iter()
            .filter(|s| validate(root, s, v, at).is_ok())
            .count();
        return if ok == 1 {
            Ok(())
        } else {
            Err(format!("{at}: matches {ok} of oneOf"))
        };
    }
    if let Some(t) = schema.get("type") {
        let types: Vec<&str> = match t {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => return Err(format!("{at}: bad type")),
        };
        let actual = match v {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(n) if n.is_u64() || n.is_i64() => "integer",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        if !types.contains(&actual) {
            return Err(format!("{at}: {actual} is not {types:?}"));
        }
    }
    if let Some(e) = schema.get("enum").and_then(Value::as_array)
        && !e.contains(v)
    {
        return Err(format!("{at}: {v} not in enum"));
    }
    if let Some(p) = schema.get("pattern").and_then(Value::as_str) {
        assert_eq!(p, "^[0-9a-f]{32}$", "validator knows only this pattern");
        let s = v.as_str().unwrap_or_default();
        if s.len() != 32
            || !s
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!("{at}: {s:?} does not match {p}"));
        }
    }
    if let Value::Object(map) = v {
        for k in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !map.contains_key(k) {
                return Err(format!("{at}: missing {k}"));
            }
        }
        let props = schema.get("properties").and_then(Value::as_object);
        for (k, val) in map {
            let here = format!("{at}.{k}");
            match props.and_then(|p| p.get(k)) {
                Some(s) => validate(root, s, val, &here)?,
                None => match schema.get("additionalProperties") {
                    Some(Value::Bool(false)) => return Err(format!("{here}: not allowed")),
                    Some(s @ Value::Object(_)) => validate(root, s, val, &here)?,
                    _ => {}
                },
            }
        }
    }
    if let (Value::Array(items), Some(s)) = (v, schema.get("items")) {
        for (i, item) in items.iter().enumerate() {
            validate(root, s, item, &format!("{at}[{i}]"))?;
        }
    }
    Ok(())
}
