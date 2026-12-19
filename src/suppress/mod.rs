//! Suppression: inline directives and content-based fingerprints (arch §6.6).
//! Config ignores live in [`crate::config::Policy`]; baselines come later.
//!
//! ```text
//! git push origin master  # git3-audit: ignore[G3101] mirror still uses master
//! # git3-audit: ignore[G3101,refs-file-write] applies to the next line
//! # git3-audit: ignore-file[G3101] whole file (first 10 lines only)
//! ```
//!
//! A directive must follow a comment marker (`#`, `//`, `--`, `;`, `REM`,
//! `::`, `<!--`, `/*`). An `ignore` without IDs covers every rule and is
//! reported as a `blanket-ignore` diagnostic.

use std::collections::BTreeMap;

use crate::extract::Diag;
use crate::source::Source;

const MARKER: &str = "git3-audit:";
/// `<!--` before `--`: the longest marker must win.
const COMMENTS: &[&str] = &[
    "<!--", "#", "//", "--", ";", "/*", "::", "REM", "rem", "Rem",
];
/// `ignore-file` must appear within this many lines.
pub const FILE_DIRECTIVE_LINES: usize = 10;

/// Rule IDs named by a directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ids {
    All,
    Some(Vec<String>),
}

impl Ids {
    pub fn covers(&self, code: &str, slug: &str) -> bool {
        match self {
            Ids::All => true,
            Ids::Some(ids) => ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(code) || id == slug),
        }
    }
}

/// Directives of one file.
#[derive(Debug, Default)]
pub struct Directives {
    /// 1-based line → directives covering it.
    lines: BTreeMap<u32, Vec<Ids>>,
    file: Vec<Ids>,
    pub diags: Vec<Diag>,
}

impl Directives {
    pub fn parse(src: &Source) -> Directives {
        let mut out = Directives::default();
        if !src.text.contains(MARKER) {
            return out;
        }
        for line in 0..src.lines.len() {
            let r = src.lines.line_range(&src.text, line);
            let text = &src.text[r];
            let Some(found) = parse_line(text) else {
                continue;
            };
            let n = (line + 1) as u32;
            match found {
                Err(msg) => out.diags.push(Diag {
                    code: "bad-directive",
                    message: format!("line {n}: {msg}"),
                }),
                Ok(d) => {
                    if d.ids == Ids::All {
                        out.diags.push(Diag {
                            code: "blanket-ignore",
                            message: format!(
                                "line {n}: ignore without rule IDs hides every rule; name them: ignore[G3xyy]"
                            ),
                        });
                    }
                    if d.file {
                        if line < FILE_DIRECTIVE_LINES {
                            out.file.push(d.ids);
                        } else {
                            out.diags.push(Diag {
                                code: "bad-directive",
                                message: format!(
                                    "line {n}: ignore-file only works in the first {FILE_DIRECTIVE_LINES} lines"
                                ),
                            });
                        }
                        continue;
                    }
                    if d.alone {
                        out.lines.entry(n + 1).or_default().push(d.ids.clone());
                    }
                    out.lines.entry(n).or_default().push(d.ids);
                }
            }
        }
        out
    }

    /// Is a finding of `code`/`slug` starting on 1-based `line` suppressed?
    pub fn covers(&self, code: &str, slug: &str, line: u32) -> bool {
        self.file.iter().any(|ids| ids.covers(code, slug))
            || self
                .lines
                .get(&line)
                .is_some_and(|v| v.iter().any(|ids| ids.covers(code, slug)))
    }
}

struct Found {
    ids: Ids,
    file: bool,
    /// The comment is the whole line: it also covers the next line.
    alone: bool,
}

/// `None`: no directive. `Some(Err)`: a malformed one.
fn parse_line(text: &str) -> Option<Result<Found, String>> {
    let at = text.find(MARKER)?;
    let before = text[..at].trim_end();
    let marker = COMMENTS.iter().find(|m| before.ends_with(*m))?;
    let lead = &before[..before.len() - marker.len()];
    // The marker starts the line or follows whitespace: not `THEOREM git3-audit:`
    // and not `"…\n# git3-audit:"` inside a string literal.
    if !(lead.is_empty() || lead.ends_with(char::is_whitespace)) {
        return None;
    }
    let code_before = lead.trim();
    let rest = text[at + MARKER.len()..].trim_start();
    let (file, rest) = if let Some(r) = rest.strip_prefix("ignore-file") {
        (true, r)
    } else if let Some(r) = rest.strip_prefix("ignore") {
        (false, r)
    } else {
        return Some(Err(format!(
            "expected `ignore[…]` or `ignore-file[…]` after `{MARKER}`"
        )));
    };
    let ids = if let Some(r) = rest.strip_prefix('[') {
        let Some(end) = r.find(']') else {
            return Some(Err("missing `]`".into()));
        };
        let ids: Vec<String> = r[..end]
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if ids.is_empty() {
            Ids::All
        } else {
            Ids::Some(ids)
        }
    } else if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Ids::All
    } else {
        return Some(Err(format!("unexpected text after `{MARKER} ignore`")));
    };
    Some(Ok(Found {
        ids,
        file,
        alone: code_before.is_empty(),
    }))
}

/// Fingerprint (ADR-08): blake3 of code, path, normalised line text and the
/// occurrence index among identical `(code, line)` pairs in the file; first
/// 16 bytes as hex. Stable when lines move; changes when the line changes.
pub fn fingerprint(code: &str, path: &str, line_text: &str, occurrence: usize) -> String {
    let norm = line_text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut h = blake3::Hasher::new();
    for part in ["v1", code, path, &norm, &occurrence.to_string()] {
        h.update(part.as_bytes());
        h.update(b"\0");
    }
    h.finalize().as_bytes()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(text: &str) -> Directives {
        Directives::parse(&Source::from_bytes(text.as_bytes().to_vec()).unwrap())
    }

    #[test]
    fn same_line_and_previous_line() {
        let d = dirs(
            "git push origin master # git3-audit: ignore[G3101] mirror\n\
             # git3-audit: ignore[G3101, refs-file-write] next line\n\
             cat .git/HEAD\n\
             echo x\n",
        );
        assert!(d.covers("G3101", "x", 1));
        assert!(!d.covers("G3102", "x", 1));
        assert!(!d.covers("G3101", "x", 2 + 2), "line 4 is not covered");
        assert!(d.covers("G3405", "refs-file-write", 3));
        assert!(d.covers("g3101", "x", 3), "codes are case-insensitive");
        assert!(d.diags.is_empty(), "{:?}", d.diags);
    }

    #[test]
    fn code_before_comment_covers_only_its_line() {
        let d = dirs("a # git3-audit: ignore[G3101]\nb\n");
        assert!(d.covers("G3101", "", 1));
        assert!(!d.covers("G3101", "", 2));
    }

    #[test]
    fn comment_syntaxes() {
        for line in [
            "// git3-audit: ignore[G3101]",
            "-- git3-audit: ignore[G3101]",
            "; git3-audit: ignore[G3101]",
            "REM git3-audit: ignore[G3101]",
            ":: git3-audit: ignore[G3101]",
            "<!-- git3-audit: ignore[G3101] -->",
            "/* git3-audit: ignore[G3101] */",
        ] {
            assert!(dirs(line).covers("G3101", "", 1), "{line}");
        }
        // Not after a comment marker: no directive.
        assert!(!dirs("echo 'git3-audit: ignore[G3101]'").covers("G3101", "", 1));
        // Marker glued to text: a string literal or a word, not a comment.
        let d =
            dirs("let s = \"a\\n# git3-audit: ignore-file[G3101]\";\nTHEOREM git3-audit: ignore\n");
        assert!(!d.covers("G3101", "", 1) && !d.covers("G3101", "", 2));
        assert!(d.diags.is_empty());
    }

    #[test]
    fn blanket_and_file_directives() {
        let d = dirs("#!/bin/sh\n# git3-audit: ignore-file[G3101]\nx # git3-audit: ignore\n");
        assert!(d.covers("G3101", "", 40));
        assert!(!d.covers("G3102", "", 40));
        assert!(d.covers("G3102", "", 3), "blanket covers every rule");
        assert_eq!(d.diags.len(), 1);
        assert_eq!(d.diags[0].code, "blanket-ignore");
        let late = format!("{}# git3-audit: ignore-file[G3101]\n", "\n".repeat(12));
        let d = dirs(&late);
        assert!(!d.covers("G3101", "", 1));
        assert_eq!(d.diags[0].code, "bad-directive");
        let d = dirs("# git3-audit: ignroe[G3101]\n# git3-audit: ignore[G3101\n");
        assert_eq!(d.diags.len(), 2);
    }

    #[test]
    fn fingerprint_ignores_whitespace_only() {
        let a = fingerprint("G3101", "a.sh", "  git push  origin master", 0);
        assert_eq!(a, fingerprint("G3101", "a.sh", "git push origin master", 0));
        assert_eq!(a.len(), 32);
        assert_ne!(a, fingerprint("G3101", "a.sh", "git push origin main", 0));
        assert_ne!(a, fingerprint("G3101", "a.sh", "git push origin master", 1));
        assert_ne!(a, fingerprint("G3101", "b.sh", "git push origin master", 0));
    }
}
