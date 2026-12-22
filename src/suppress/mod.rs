//! Suppression: inline directives and content-based fingerprints (arch §6.6).
//! Config ignores live in [`crate::config::Policy`], baselines in [`baseline`].
//!
//! ```text
//! git push origin master  # git3-audit: ignore[G3101] mirror still uses master
//! # git3-audit: ignore[G3101,refs-file-write] applies to the next line
//! # git3-audit: ignore-file[G3101] whole file (first 10 lines only)
//! ```
//!
//! A directive must follow a comment marker (`#`, `//`, `--`, `;`, `REM`,
//! `::`, `<!--`, `/*`, `<#`). An `ignore` without IDs covers every rule and is
//! reported as a `blanket-ignore` diagnostic.

use std::collections::{BTreeMap, BTreeSet};

use crate::extract::Diag;
use crate::source::Source;

pub mod baseline;

const MARKER: &str = "git3-audit:";
/// `<!--` before `--`, `<#` before `#`: the longest marker must win.
const COMMENTS: &[&str] = &[
    "<!--", "<#", "#", "//", "--", ";", "/*", "::", "REM", "rem", "Rem",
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
    /// Number of the first ID that names this rule; 0 for every rule.
    pub fn position(&self, code: &str, slug: &str) -> Option<usize> {
        match self {
            Ids::All => Some(0),
            Ids::Some(ids) => ids
                .iter()
                .position(|id| id.eq_ignore_ascii_case(code) || id == slug),
        }
    }
}

/// What one directive ignores, and the text after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignore {
    pub ids: Ids,
    pub reason: Option<String>,
}

/// One directive that works, and where it is.
#[derive(Debug)]
pub struct Directive {
    pub ignore: Ignore,
    /// 1-based.
    pub line: u32,
    /// Byte offset of its comment marker.
    pub at: usize,
    /// `ignore-file`.
    pub file: bool,
    /// IDs (see [`Ids::position`]) that covered a finding, see
    /// [`Directives::mark`].
    pub used: BTreeSet<usize>,
}

/// Directives of one file.
#[derive(Debug, Default)]
pub struct Directives {
    pub all: Vec<Directive>,
    /// 1-based line → directives covering it, as numbers in `all`.
    lines: BTreeMap<u32, Vec<usize>>,
    /// Those that cover the whole file.
    file: Vec<usize>,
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
            let start = r.start;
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
                    if d.ignore.ids == Ids::All {
                        out.diags.push(Diag {
                            code: "blanket-ignore",
                            message: format!(
                                "line {n}: ignore without rule IDs hides every rule; name them: ignore[G3xyy]"
                            ),
                        });
                    }
                    if d.file {
                        if line < FILE_DIRECTIVE_LINES {
                            out.file.push(out.all.len());
                        } else {
                            out.diags.push(Diag {
                                code: "bad-directive",
                                message: format!(
                                    "line {n}: ignore-file only works in the first {FILE_DIRECTIVE_LINES} lines"
                                ),
                            });
                            continue;
                        }
                    } else {
                        if d.alone {
                            out.lines.entry(n + 1).or_default().push(out.all.len());
                        }
                        out.lines.entry(n).or_default().push(out.all.len());
                    }
                    out.all.push(Directive {
                        ignore: d.ignore,
                        line: n,
                        at: start + d.at,
                        file: d.file,
                        used: BTreeSet::new(),
                    });
                }
            }
        }
        out
    }

    /// The directive that suppresses a finding of `code`/`slug` starting on
    /// 1-based `line`.
    pub fn find(&self, code: &str, slug: &str, line: u32) -> Option<&Ignore> {
        self.on(line)
            .map(|i| &self.all[i].ignore)
            .find(|d| d.ids.position(code, slug).is_some())
    }

    /// Directives covering 1-based `line`.
    fn on(&self, line: u32) -> impl Iterator<Item = usize> {
        self.file
            .iter()
            .chain(self.lines.get(&line).into_iter().flatten())
            .copied()
    }

    /// Note every directive that covers this finding as used. All of them,
    /// not only the one [`Directives::find`] returns: of two that cover the
    /// same finding neither is reported, or removing both would show it.
    pub fn mark(&mut self, code: &str, slug: &str, line: u32) {
        for i in self.on(line).collect::<Vec<_>>() {
            let d = &mut self.all[i];
            d.used.extend(d.ignore.ids.position(code, slug));
        }
    }

    /// Is a finding of `code`/`slug` starting on 1-based `line` suppressed?
    pub fn covers(&self, code: &str, slug: &str, line: u32) -> bool {
        self.find(code, slug, line).is_some()
    }
}

struct Found {
    ignore: Ignore,
    /// Offset of the comment marker in the line.
    at: usize,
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
    // `@# …` in a Makefile: a comment that make does not print
    let bare = lead.trim_end_matches(['@', '-', '+']);
    let lead = if *marker == "#" && bare.trim().is_empty() {
        bare
    } else {
        lead
    };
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
    let (ids, reason) = if let Some(r) = rest.strip_prefix('[') {
        let Some(end) = r.find(']') else {
            return Some(Err("missing `]`".into()));
        };
        let ids: Vec<String> = r[..end]
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let ids = if ids.is_empty() {
            Ids::All
        } else {
            Ids::Some(ids)
        };
        (ids, &r[end + 1..])
    } else if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        (Ids::All, rest)
    } else {
        return Some(Err(format!("unexpected text after `{MARKER} ignore`")));
    };
    let reason = reason.trim_end();
    let reason = ["-->", "*/", "#>"]
        .iter()
        .find_map(|end| reason.strip_suffix(end))
        .unwrap_or(reason)
        .trim();
    Some(Ok(Found {
        ignore: Ignore {
            ids,
            reason: (!reason.is_empty()).then(|| reason.to_string()),
        },
        at: lead.len(),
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
    fn reasons_are_kept() {
        let reason = |line: &str| dirs(line).find("G3101", "", 1).unwrap().reason.clone();
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            reason("x # git3-audit: ignore[G3101]  old [a] mirror "),
            some("old [a] mirror")
        );
        assert_eq!(
            reason("<!-- git3-audit: ignore[G3101] docs -->"),
            some("docs")
        );
        assert_eq!(reason("/* git3-audit: ignore[G3101] */"), None);
        assert_eq!(reason("<# git3-audit: ignore[G3101] old #>"), some("old"));
        assert_eq!(reason("# git3-audit: ignore all of it"), some("all of it"));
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
            "<# git3-audit: ignore[G3101] #>",
            "\t@# git3-audit: ignore[G3101]",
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
