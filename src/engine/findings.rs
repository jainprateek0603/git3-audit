//! Rule hits → findings: file positions, snippet, mechanical confidence
//! adjustment, fix selection by `min_git`, suppression, fingerprints (arch §6.4–6.6).

use std::collections::HashMap;
use std::ops::Range;

use crate::config::Policy;
use crate::engine::{SuppressedBy, SuppressedFinding};
use crate::extract::{SpanMap, Unit};
use crate::rules::{At, Finding, FixTemplate, Hit, Related, Rule, Snippet};
use crate::source::Source;
use crate::suppress::{self, Directives};

/// Snippet text longer than this is cut to a window around the span.
const SNIPPET_MAX: usize = 400;
const SNIPPET_LINES: usize = 6;

/// Per-file counts of what policy removed.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Removed {
    pub config: usize,
    pub inline: usize,
    pub below_confidence: usize,
}

pub(crate) struct FileFindings {
    pub findings: Vec<Finding>,
    pub suppressed: Vec<SuppressedFinding>,
    pub removed: Removed,
    pub diags: Vec<crate::extract::Diag>,
}

/// Place, adjust and filter one file's hits.
pub(crate) fn finish(
    rel: &str,
    src: &Source,
    units: &[Unit],
    hits: Vec<(Option<usize>, Hit)>,
    rules: &[&dyn Rule],
    policy: &Policy,
) -> FileFindings {
    let directives = Directives::parse(src);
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
    for finding in all {
        let f = &finding;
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
        } else {
            findings.push(finding);
        }
    }
    let diags = if policy.inline_ignores && had_findings {
        directives.diags
    } else {
        Vec::new()
    };
    FileFindings {
        findings,
        suppressed,
        removed,
        diags,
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
