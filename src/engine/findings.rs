//! Rule hits → findings: file positions, snippet, mechanical confidence
//! adjustment, fix selection by `min_git`, suppression, fingerprints (arch §6.4–6.6).

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use crate::classify::FileKind;
use crate::config::{IgnoreUse, Policy};
use crate::engine::{SuppressedBy, SuppressedFinding};
use crate::extract::{Diag, SpanMap, Unit};
use crate::rules::{At, Finding, FixTemplate, Hit, Related, Rule, Snippet};
use crate::source::Source;
use crate::suppress::{self, Directives, Ids};

/// Snippet text longer than this is cut to a window around the span.
const SNIPPET_MAX: usize = 400;
const SNIPPET_LINES: usize = 6;

/// Per-file counts of what policy removed.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Removed {
    pub config: usize,
    pub inline: usize,
    pub baseline: usize,
    pub below_confidence: usize,
}

pub(crate) struct FileFindings {
    pub findings: Vec<Finding>,
    pub suppressed: Vec<SuppressedFinding>,
    pub removed: Removed,
    pub diags: Vec<Diag>,
    /// Baseline entries whose finding exists, shown or not.
    pub baseline_seen: Vec<usize>,
    /// Config ignores that matched (only for `--report-unused-ignores`).
    pub ignores_used: IgnoreUse,
}

/// Place, adjust and filter one file's hits.
pub(crate) fn finish(
    rel: &str,
    kind: FileKind,
    src: &Source,
    units: &[Unit],
    hits: Vec<(Option<usize>, Hit)>,
    rules: &[&dyn Rule],
    policy: &Policy,
) -> FileFindings {
    let mut directives = Directives::parse(src);
    let mut all: Vec<Finding> = Vec::with_capacity(hits.len());
    for (unit, hit) in hits {
        let Some(rule) = rules.iter().find(|r| r.meta().code == hit.code) else {
            continue;
        };
        let meta = rule.meta();
        let (range, approx, degraded) = place(&hit.at, unit.map(|u| &units[u]), src);
        let minus = hit.minus + u8::from(approx) + u8::from(degraded) + u8::from(src.lossy);
        let works = |f: &FixTemplate| f.min_git <= policy.min_git;
        let usable = meta
            .fixes
            .iter()
            .position(|f| hit.fix == Some(f.id) && works(f))
            .or_else(|| meta.fixes.iter().position(works));
        let fix = usable.map(|i| meta.fixes[i]);
        let also = meta
            .fixes
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != usable)
            .map(|(_, f)| *f)
            .collect();
        let related = hit
            .related
            .iter()
            .map(|(at, message)| {
                let range = place(at, unit.map(|u| &units[u]), src).0;
                Related {
                    path: rel.to_string(),
                    start: src.pos(range.start),
                    end: src.pos(range.end),
                    message: message.clone(),
                }
            })
            .collect();
        all.push(Finding {
            code: meta.code,
            slug: meta.slug,
            title: meta.title,
            severity: policy.severity(meta.code, hit.severity.unwrap_or(meta.severity)),
            confidence: meta.confidence.lower(minus),
            status: meta.status,
            path: rel.to_string(),
            start: src.pos(range.start),
            end: src.pos(range.end),
            message: hit.message,
            snippet: snippet(src, range),
            fix,
            also,
            related,
            fingerprint: String::new(),
        });
    }
    all.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    all.dedup_by(|a, b| a.code == b.code && a.start == b.start && a.end == b.end);

    // Fingerprints over every finding, before suppression, so they do not
    // depend on which ignores are active.
    let mut seen: HashMap<(&str, String), usize> = HashMap::new();
    for f in &mut all {
        let line = line_text(src, f.start.line);
        let norm = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let n = seen.entry((f.code, norm)).or_default();
        f.fingerprint = suppress::fingerprint(f.code, rel, line, *n);
        *n += 1;
    }

    // Directive problems matter only where a directive could hide something;
    // elsewhere (test fixtures, docs in code) they are noise.
    let had_findings = !all.is_empty();
    let mut removed = Removed::default();
    let mut findings = Vec::with_capacity(all.len());
    let mut suppressed = Vec::new();
    let mut baseline_seen = Vec::new();
    let mut ignores_used = IgnoreUse::new();
    for finding in all {
        let f = &finding;
        directives.mark(f.code, f.slug, f.start.line);
        if policy.report_unused_ignores {
            policy.mark_ignores(f.code, rel, &mut ignores_used);
        }
        let known = policy.baseline.as_ref().and_then(|b| b.find(f));
        baseline_seen.extend(known);
        if let Some(ignore) = policy.path_ignore(f.code, rel) {
            removed.config += 1;
            suppressed.push(SuppressedFinding {
                by: SuppressedBy::Config,
                reason: ignore.reason.clone(),
                finding,
            });
        } else if let Some(d) = directives
            .find(f.code, f.slug, f.start.line)
            .filter(|_| policy.inline_ignores)
        {
            removed.inline += 1;
            suppressed.push(SuppressedFinding {
                by: SuppressedBy::Inline,
                reason: d.reason.clone(),
                finding,
            });
        } else if f.confidence < policy.min_confidence {
            removed.below_confidence += 1;
        } else if known.is_some() {
            removed.baseline += 1;
            suppressed.push(SuppressedFinding {
                by: SuppressedBy::Baseline,
                reason: None,
                finding,
            });
        } else {
            findings.push(finding);
        }
    }
    let mut diags = Vec::new();
    if policy.inline_ignores {
        if had_findings {
            diags.append(&mut directives.diags);
        }
        check_directives(&directives, kind, src, rules, policy, &mut diags);
    }
    FileFindings {
        findings,
        suppressed,
        removed,
        diags,
        baseline_seen,
        ignores_used,
    }
}

/// `--deny-blanket-ignores` and `--report-unused-ignores` for one file.
fn check_directives(
    directives: &Directives,
    kind: FileKind,
    src: &Source,
    rules: &[&dyn Rule],
    policy: &Policy,
    diags: &mut Vec<Diag>,
) {
    let (deny, unused) = (policy.deny_blanket_ignores, policy.report_unused_ignores);
    if !(deny || unused) || directives.all.is_empty() {
        return;
    }
    // In source code, a directive inside a string or quoted in another
    // comment is a test input or documentation, unless it hides something.
    // So is one in a PowerShell string (here-strings) or a `define` block.
    let opaque = match kind {
        FileKind::Code(lang) => crate::analyze::code_opaque(lang, &src.text),
        FileKind::Pwsh => crate::analyze::pwsh_text(&src.text).map_or_else(Vec::new, |t| t.strings),
        FileKind::Makefile => crate::extract::makefile_defines(&src.text),
        _ => Vec::new(),
    };
    let quoted = |at: usize| opaque.iter().any(|s| s.start < at && at < s.end);
    if deny {
        // The errors below replace the notes.
        diags.retain(|d| d.code != "blanket-ignore");
    }
    for d in &directives.all {
        if d.used.is_empty() && quoted(d.at) {
            continue;
        }
        let what = if d.file { "ignore-file" } else { "ignore" };
        let mut push = |code, message: String| {
            diags.push(Diag {
                code,
                message: format!("line {}: {message}", d.line),
            });
        };
        let Ids::Some(ids) = &d.ignore.ids else {
            if deny {
                push(
                    super::DENIED_IGNORE,
                    format!("{what} without rule IDs is not allowed; name them: {what}[G3xyy]"),
                );
            }
            if unused && d.used.is_empty() {
                push(
                    super::UNUSED_IGNORE,
                    format!("this {what} matches no finding"),
                );
            }
            continue;
        };
        if !unused {
            continue;
        }
        let (mut idle, mut unknown) = (Vec::new(), Vec::new());
        // An ID written twice counts once.
        let mut names = BTreeSet::new();
        for (i, id) in ids.iter().enumerate() {
            if d.used.contains(&i) || !names.insert(id) {
                continue;
            }
            if crate::rules::find(rules, id).is_some() {
                idle.push(id.as_str());
            } else if crate::rules::find(crate::rules::RULES, id).is_none() {
                unknown.push(id.as_str());
            } // else the rule is off: nobody looked
        }
        if !idle.is_empty() {
            push(
                super::UNUSED_IGNORE,
                format!("{what}[{}] matches no finding", idle.join(", ")),
            );
        }
        if !unknown.is_empty() {
            push(
                super::UNUSED_IGNORE,
                format!("{what}[{}] names no known rule", unknown.join(", ")),
            );
        }
    }
}

/// File byte range of a hit; whether the span is approximate; whether the
/// region came from a degraded extraction.
fn place(at: &At, unit: Option<&Unit>, src: &Source) -> (Range<usize>, bool, bool) {
    let clamp = |r: Range<usize>| {
        let s = floor(src, r.start);
        s..floor(src, r.end).max(s)
    };
    match at {
        At::File(r) => (clamp(r.clone()), false, false),
        At::Region { region, span } => {
            let Some(reg) = unit.and_then(|u| u.regions.get(*region)) else {
                return (0..0, true, false);
            };
            let point = matches!(reg.map, SpanMap::Point(_));
            (
                clamp(reg.map.to_file_range(span.clone())),
                reg.approx || point,
                reg.degraded,
            )
        }
    }
}

fn floor(src: &Source, mut i: usize) -> usize {
    i = i.min(src.text.len());
    while !src.text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Content of 1-based `line`.
fn line_text(src: &Source, line: u32) -> &str {
    let l = (line as usize).saturating_sub(1).min(src.lines.len() - 1);
    &src.text[src.lines.line_range(&src.text, l)]
}

/// Whole lines covering `range` (at most `SNIPPET_LINES`), cut to a window
/// around the span when very long (minified files).
fn snippet(src: &Source, range: Range<usize>) -> Snippet {
    let first = src.lines.line_of(range.start);
    let last_byte = if range.is_empty() {
        range.start
    } else {
        range.end - 1
    };
    let last = src.lines.line_of(last_byte).min(first + SNIPPET_LINES - 1);
    let start = src.lines.line_range(&src.text, first).start;
    let end = src.lines.line_range(&src.text, last).end;
    let mut text_range = start..end.max(start);
    let mut span = range.start.max(start)..range.end.min(text_range.end).max(range.start);
    if text_range.len() > SNIPPET_MAX {
        let lo = floor(
            src,
            span.start
                .saturating_sub(SNIPPET_MAX / 4)
                .max(text_range.start),
        );
        let hi = floor(src, (span.end + SNIPPET_MAX / 4).min(text_range.end));
        let hi = floor(src, hi.min(lo + SNIPPET_MAX)).max(lo);
        text_range = lo..hi;
        span = span.start.min(hi)..span.end.min(hi);
    }
    Snippet {
        line: (first + 1) as u32,
        text: src.text[text_range.clone()].to_string(),
        span: span.start - text_range.start..span.end - text_range.start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(t: &str) -> Source {
        Source::from_bytes(t.as_bytes().to_vec()).unwrap()
    }

    #[test]
    fn snippet_covers_whole_lines() {
        let s = src("a\nxx git init yy\nb\n");
        let sn = snippet(&s, 5..13);
        assert_eq!(sn.line, 2);
        assert_eq!(sn.text, "xx git init yy");
        assert_eq!(&sn.text[sn.span.clone()], "git init");
    }

    #[test]
    fn snippet_windows_long_lines() {
        let long = format!("{}git init{}", "x".repeat(5000), "é".repeat(3000));
        let s = src(&long);
        let sn = snippet(&s, 5000..5008);
        assert!(sn.text.len() <= SNIPPET_MAX);
        assert_eq!(&sn.text[sn.span.clone()], "git init");
    }

    #[test]
    fn crlf_snippet_has_no_cr() {
        let s = src("git init\r\nnext\r\n");
        let sn = snippet(&s, 0..8);
        assert_eq!(sn.text, "git init");
    }
}
