//! G32xx: object IDs. Git 3.0 creates SHA-256 repositories, whose object IDs
//! are 64 hex digits, and whose well-known IDs (null, empty tree, empty
//! blob) differ from SHA-1's.
//!
//! Literal rules: they read string and regex literals in source code, and
//! the text outside comments everywhere else (shell words, YAML scalars,
//! Dockerfile instructions, gitconfig values).

use std::ops::Range;

use super::{
    ALL_GIT, At, Confidence, Example, FileCtx, FixTemplate, Hit, Premise, PremiseStatus, Rule,
    RuleMeta, Severity, Sink,
};
use crate::analyze::code_literals;
use crate::classify::{CodeLang, FileKind};

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git: ALL_GIT,
    }
}

/// Text a literal rule reads, and where it is in the file.
struct Piece<'a> {
    text: &'a str,
    /// File offset of `text[0]`, when `text` is the file's bytes.
    base: Option<usize>,
    /// Reported when `base` is `None` (a string whose escapes changed it).
    span: Range<usize>,
}

impl Piece<'_> {
    fn at(&self, r: Range<usize>) -> At {
        At::File(match self.base {
            Some(b) => b + r.start..b + r.end,
            None => self.span.clone(),
        })
    }
}

/// A rule over the literal text of one file.
pub(super) struct LiteralRule {
    meta: RuleMeta,
    /// Cheap whole-file test: skip the file unless one of these occurs
    /// (ASCII case-insensitive).
    needles: &'static [&'static str],
    check: fn(&FileCtx<'_>, &Piece<'_>, &mut Vec<Found>),
}

/// A match inside one piece.
struct Found {
    range: Range<usize>,
    message: String,
    minus: u8,
    fix: Option<&'static str>,
    severity: Option<Severity>,
}

impl Rule for LiteralRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_file(&self, file: &FileCtx<'_>, sink: &mut Sink) {
        let text = &file.source.text;
        let lower = text.to_ascii_lowercase();
        if !self.needles.iter().any(|n| lower.contains(n)) {
            return;
        }
        let mut found = Vec::new();
        let mut each = |p: &Piece<'_>| {
            (self.check)(file, p, &mut found);
            for f in found.drain(..) {
                sink.push(Hit {
                    code: self.meta.code,
                    at: p.at(f.range),
                    message: f.message,
                    minus: f.minus,
                    fix: f.fix,
                    related: Vec::new(),
                    severity: f.severity,
                });
            }
        };
        match file.kind {
            FileKind::Code(lang) => {
                for l in code_literals(lang, text) {
                    each(&Piece {
                        text: &l.text,
                        base: l.base,
                        span: l.span,
                    });
                }
            }
            FileKind::Docs => {}
            kind => {
                for r in uncommented(text, kind == FileKind::GitConfig) {
                    each(&Piece {
                        text: &text[r.clone()],
                        base: Some(r.start),
                        span: r,
                    });
                }
            }
        }
    }
}

/// Per line, the part before a `#` comment (`;` too in gitconfig). A `#`
/// starts a comment at the start of a line or after whitespace, outside
/// quotes: `$#`, `${#x}` and `a#b` do not. Quotes are tracked per line.
fn uncommented(text: &str, semicolon: bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let b = line.as_bytes();
        let (mut single, mut double) = (false, false);
        let mut end = b.len();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            match c {
                b'\\' if !single => i += 1,
                b'\'' if !double => single = !single,
                b'"' if !single => double = !double,
                b'#' | b';' if !single && !double => {
                    let starts = i == 0 || b[i - 1].is_ascii_whitespace();
                    if starts && (c == b'#' || semicolon) {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        if end > 0 {
            out.push(start..start + end);
        }
        start += b.len();
    }
    out
}

// ---------------------------------------------------------------- regexes

/// A hex character class with a repetition count: `[0-9a-f]{40}`.
#[derive(Debug, PartialEq, Eq)]
struct HexRun {
    range: Range<usize>,
    lo: u32,
    /// `None`: no upper bound (`{40,}`).
    hi: Option<u32>,
    /// `\{40\}` (POSIX BRE).
    bre: bool,
}

/// Every hex class followed by a `{…}` count in `t`.
fn hex_runs(t: &str, ruby: bool) -> Vec<HexRun> {
    let b = t.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let class_end = if b[i] == b'[' {
            hex_class(b, i)
        } else if ruby && b[i..].starts_with(b"\\h") {
            Some(i + 2)
        } else {
            None
        };
        let Some(end) = class_end else {
            i += 1 + usize::from(b[i] == b'\\');
            continue;
        };
        match count(b, end) {
            Some((lo, hi, bre, q_end)) => {
                out.push(HexRun {
                    range: i..q_end,
                    lo,
                    hi,
                    bre,
                });
                i = q_end;
            }
            None => i = end,
        }
    }
    out
}

/// End of a bracket class at `open` that is exactly the hex digits
/// (`[0-9a-f]`, `[a-fA-F0-9]`, `[\da-f]`, `[[:xdigit:]]`).
fn hex_class(b: &[u8], open: usize) -> Option<usize> {
    let mut i = open + 1;
    let (mut digits, mut letters) = (false, false);
    loop {
        let rest = b.get(i..)?;
        if rest.starts_with(b"[:xdigit:]") {
            (digits, letters) = (true, true);
            i += 10;
        } else if rest.starts_with(b"0-9") {
            digits = true;
            i += 3;
        } else if rest.starts_with(b"\\d") {
            digits = true;
            i += 2;
        } else if rest.starts_with(b"a-f") || rest.starts_with(b"A-F") {
            letters = true;
            i += 3;
        } else if rest.first() == Some(&b']') {
            return (digits && letters).then_some(i + 1);
        } else {
            return None;
        }
    }
}

/// `{n}`, `{m,n}`, `{m,}` or the BRE `\{…\}` at `at`: (lo, hi, bre, end).
fn count(b: &[u8], at: usize) -> Option<(u32, Option<u32>, bool, usize)> {
    let bre = b.get(at..)?.starts_with(b"\\{");
    let mut i = at + if bre { 2 } else { 1 };
    if !bre && b.get(at) != Some(&b'{') {
        return None;
    }
    let num = |i: &mut usize| {
        let s = *i;
        while b.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        std::str::from_utf8(&b[s..*i]).ok()?.parse::<u32>().ok()
    };
    let lo = num(&mut i)?;
    let hi = if b.get(i) == Some(&b',') {
        i += 1;
        num(&mut i)
    } else {
        Some(lo)
    };
    let close: &[u8] = if bre { b"\\}" } else { b"}" };
    b.get(i..)?
        .starts_with(close)
        .then_some((lo, hi, bre, i + close.len()))
}

/// The literal also admits 64-digit IDs somewhere (`{64}`, a `{24}` tail,
/// `{40,64}`, `{40,}`), so a `{40}` in it is one half of a 40-or-64 test.
fn admits_64(runs: &[HexRun]) -> bool {
    runs.iter().any(|r| match r.hi {
        None => true,
        Some(hi) => hi == 24 || hi >= 64,
    })
}

fn is_ruby(kind: FileKind) -> bool {
    kind == FileKind::Code(CodeLang::Ruby)
}

pub(super) static G3201: LiteralRule = LiteralRule {
    meta: RuleMeta {
        code: "G3201",
        slug: "oid-regex-sha1-only",
        title: "object ID pattern matches only SHA-1",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::High,
        fixes: &[
            fix(
                "ere",
                "accept 40 or 64 hex digits: `[0-9a-f]{40}(?:[0-9a-f]{24})?` (ERE without `?:`: `[0-9a-f]{40}([0-9a-f]{24})?`)",
            ),
            fix(
                "bre",
                "accept 40 or 64 hex digits: `[0-9a-f]\\{40\\}\\([0-9a-f]\\{24\\}\\)\\{0,1\\}`",
            ),
            fix(
                "ask-git",
                "ask Git instead: `git rev-parse -q --verify \"$x^{object}\"`",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.py", "OID = re.compile(r\"^[0-9a-f]{40}$\")\n"),
            Example::fires("a.js", "if (/^[a-f0-9]{40}$/.test(sha)) ok();\n"),
            Example::fires("a.sh", "git rev-parse HEAD | grep -E '^[0-9a-f]{40}$'\n"),
            Example::fires("a.sh", "[[ $s =~ ^[[:xdigit:]]{40}$ ]] || exit 1\n"),
            Example::fires("a.sh", "sed -n 's/^\\([0-9a-f]\\{40\\}\\).*/\\1/p' log\n"),
            Example::fires("a.rb", "abort unless sha =~ /\\A\\h{40}\\z/\n"),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - run: echo \"$SHA\" | grep -qE '^[0-9A-Fa-f]{40}$'\n",
            ),
            Example::silent("a.py", "OID = re.compile(r\"^[0-9a-f]{40,64}$\")\n"),
            Example::silent(
                "a.py",
                "OID = re.compile(r\"^[0-9a-f]{40}([0-9a-f]{24})?$\")\n",
            ),
            Example::silent(
                "a.go",
                "var oid = regexp.MustCompile(`^(?:[0-9a-f]{40}|[0-9a-f]{64})$`)\n",
            ),
            Example::silent(
                "a.sh",
                "grep -E '^[0-9a-f]{64}$' ids # git oids, not [0-9a-f]{40}\n",
            ),
            Example::silent("a.py", "PHONE = re.compile(r\"^[0-9]{40}$\")\n"),
            Example::silent("a.py", "# git ids look like [0-9a-f]{40}\nx = 1\n"),
        ],
    },
    needles: &["{40"],
    check: |file, p, out| {
        let runs = hex_runs(p.text, is_ruby(file.kind));
        if admits_64(&runs) {
            return;
        }
        for r in runs.into_iter().filter(|r| r.lo == 40 && r.hi == Some(40)) {
            let pat = &p.text[r.range.clone()];
            out.push(Found {
                message: format!(
                    "`{pat}` matches only SHA-1 object IDs; SHA-256 IDs (the Git 3.0 default) have 64 hex digits"
                ),
                minus: 0,
                fix: Some(if r.bre { "bre" } else { "ere" }),
                severity: None,
                range: r.range,
            });
        }
    },
};

pub(super) static G3202: LiteralRule = LiteralRule {
    meta: RuleMeta {
        code: "G3202",
        slug: "oid-regex-max-40",
        title: "object ID pattern stops at 40 digits",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::High,
        fixes: &[fix(
            "max-64",
            "raise the upper bound to 64: `[0-9a-f]{7,64}`",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.py", "REV = re.compile(r\"\\b[0-9a-f]{7,40}\\b\")\n"),
            Example::fires("a.js", "const rev = /^[0-9a-fA-F]{4,40}$/;\n"),
            Example::fires("a.sh", "git log --oneline | grep -oE '^[0-9a-f]{7,40}'\n"),
            Example::fires("a.sh", "expr \"$r\" : '[0-9a-f]\\{7,40\\}$'\n"),
            Example::fires("a.py", "REV = \"[0-9a-f]\\\\{7,40\\\\}\"\n"),
            Example::silent("a.py", "REV = re.compile(r\"\\b[0-9a-f]{7,64}\\b\")\n"),
            Example::silent(
                "a.py",
                "REV = re.compile(r\"[0-9a-f]{40}\")  # G3201, not this rule\n",
            ),
            Example::silent("a.py", "N = re.compile(r\"[0-9]{1,40}\")\n"),
            Example::silent("a.sh", "# matches [0-9a-f]{7,40}\ngit log\n"),
        ],
    },
    needles: &[",40}", ",40\\"],
    check: |file, p, out| {
        let runs = hex_runs(p.text, is_ruby(file.kind));
        if admits_64(&runs) {
            return;
        }
        for r in runs.into_iter().filter(|r| r.lo < 40 && r.hi == Some(40)) {
            let pat = &p.text[r.range.clone()];
            out.push(Found {
                message: format!(
                    "`{pat}` rejects full SHA-256 object IDs (64 hex digits, the Git 3.0 default)"
                ),
                minus: 0,
                fix: None,
                severity: None,
                range: r.range,
            });
        }
    },
};

// ------------------------------------------------------- well-known OIDs

struct WellKnown {
    sha1: &'static str,
    what: &'static str,
    sha256: &'static str,
    fix: &'static str,
}

const WELL_KNOWN: &[WellKnown] = &[
    WellKnown {
        sha1: "0000000000000000000000000000000000000000",
        what: "null object ID",
        sha256: "64 zeros",
        fix: "null-oid",
    },
    WellKnown {
        sha1: "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        what: "empty tree",
        sha256: "`6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321`",
        fix: "empty-tree",
    },
    WellKnown {
        sha1: "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
        what: "empty blob",
        sha256: "`473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813`",
        fix: "empty-blob",
    },
];

const HOOKS: &[&str] = &[
    "pre-receive",
    "update",
    "post-receive",
    "pre-push",
    "reference-transaction",
];

/// Error where the value meets real object IDs: hooks, CI, shell, Docker.
fn well_known_severity(file: &FileCtx<'_>) -> Severity {
    let name = file.rel.rsplit('/').next().unwrap_or(file.rel);
    let stem = name.split('.').next().unwrap_or(name);
    let scripted = matches!(
        file.kind,
        FileKind::Shell { .. }
            | FileKind::Pwsh
            | FileKind::Cmd
            | FileKind::GhaWorkflow
            | FileKind::GhaAction
            | FileKind::GitlabCi
            | FileKind::CiYaml(_)
            | FileKind::Dockerfile
    );
    let hook = HOOKS.contains(&name) || (HOOKS.contains(&stem) && file.rel.contains("hook"));
    if scripted || hook {
        Severity::Error
    } else {
        Severity::Warning
    }
}

pub(super) static G3203: LiteralRule = LiteralRule {
    meta: RuleMeta {
        code: "G3203",
        slug: "sha1-well-known-oid",
        title: "hard-coded SHA-1 object ID",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        fixes: &[
            fix(
                "null-oid",
                "test for all zeros at any length: `case $oid in *[!0]*) ;; *) echo null ;; esac`, or build it: `zero=$(git hash-object --stdin </dev/null | tr '0-9a-f' '0')`",
            ),
            fix("empty-tree", "`$(git hash-object -t tree /dev/null)`"),
            fix("empty-blob", "`$(git hash-object -t blob /dev/null)`"),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                "hooks/pre-receive",
                "while read old new ref; do\n  [ \"$old\" = 0000000000000000000000000000000000000000 ] && echo created\ndone\n",
            ),
            Example::fires(
                "a.sh",
                "git diff --stat 4b825dc642cb6eb9a060e54bf8d69288fbee4904 HEAD\n",
            ),
            Example::fires(
                "a.py",
                "EMPTY_BLOB = \"e69de29bb2d1d6434b8b29ae775ad8c2e48c5391\"\n",
            ),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    if: github.event.before != '0000000000000000000000000000000000000000'\n    steps:\n      - run: git log\n",
            ),
            Example::fires(
                "a.js",
                "const ZERO = '0000000000000000000000000000000000000000';\n",
            ),
            Example::silent(
                "a.sh",
                "zero=$(git hash-object --stdin </dev/null | tr '0-9a-f' '0')\n[ \"$old\" = \"$zero\" ]\n",
            ),
            Example::silent(
                "a.sh",
                "[ \"$old\" = 0000000000000000000000000000000000000000000000000000000000000000 ] # git\n",
            ),
            Example::silent(
                "a.sh",
                "# was 4b825dc642cb6eb9a060e54bf8d69288fbee4904 under SHA-1\ngit diff $(git hash-object -t tree /dev/null)\n",
            ),
            Example::silent(
                "a.py",
                "TREE = \"4b825dc642cb6eb9a060e54bf8d69288fbee49041\"  # git\n",
            ),
        ],
    },
    needles: &[
        "0000000000000000000000000000000000000000",
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    ],
    check: |file, p, out| {
        let lower = p.text.to_ascii_lowercase();
        let b = lower.as_bytes();
        let hex = |i: Option<usize>| i.and_then(|i| b.get(i)).is_some_and(u8::is_ascii_hexdigit);
        for w in WELL_KNOWN {
            for (at, _) in lower.match_indices(w.sha1) {
                let end = at + w.sha1.len();
                // part of a longer hex run (e.g. the 64-zero SHA-256 null ID)
                if hex(at.checked_sub(1)) || hex(Some(end)) {
                    continue;
                }
                // 40 zeros in a file that never mentions git may be padding
                let minus = u8::from(
                    w.fix == "null-oid" && !file.source.text.to_ascii_lowercase().contains("git"),
                );
                out.push(Found {
                    range: at..end,
                    message: format!(
                        "this is the SHA-1 {}; in SHA-256 repositories (the Git 3.0 default) it is {}",
                        w.what, w.sha256
                    ),
                    minus,
                    fix: Some(w.fix),
                    severity: Some(well_known_severity(file)),
                });
            }
        }
    },
};

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(t: &str) -> Vec<(u32, Option<u32>, bool)> {
        hex_runs(t, false)
            .into_iter()
            .map(|r| (r.lo, r.hi, r.bre))
            .collect()
    }

    #[test]
    fn hex_classes_and_counts() {
        assert_eq!(runs("^[0-9a-f]{40}$"), [(40, Some(40), false)]);
        assert_eq!(runs("[A-Fa-f0-9]{7,40}"), [(7, Some(40), false)]);
        assert_eq!(runs("[[:xdigit:]]\\{40\\}"), [(40, Some(40), true)]);
        assert_eq!(runs("[\\da-f]{40,}"), [(40, None, false)]);
        assert!(runs("[0-9]{40} [^0-9a-f]{40} [0-9a-z]{40} [0-9a-f]+").is_empty());
        assert!(hex_runs("\\h{40}", false).is_empty());
        assert_eq!(hex_runs("\\h{40}", true).len(), 1);
    }

    #[test]
    fn comments_are_cut() {
        let t = "a # b\n# c\nx=$# '#' y#z\n[core] ; n\n";
        let parts: Vec<&str> = uncommented(t, true).into_iter().map(|r| &t[r]).collect();
        assert_eq!(parts, ["a ", "x=$# '#' y#z\n", "[core] "]);
    }

    #[test]
    fn well_known_severity_follows_the_file() {
        let sev = |path: &str, text: &str| {
            crate::engine::scan_text(path, text)
                .into_iter()
                .find(|f| f.code == "G3203")
                .map(|f| (f.severity, f.confidence))
        };
        let zero = "0000000000000000000000000000000000000000";
        assert_eq!(
            sev("a.sh", &format!("[ $o = {zero} ]\n")),
            Some((Severity::Error, Confidence::Medium)),
            "never mentions git"
        );
        assert_eq!(
            sev("a.py", &format!("git = '{zero}'\n")),
            Some((Severity::Warning, Confidence::High))
        );
        assert_eq!(
            sev("hooks/pre-push.py", &format!("git = '{zero}'\n")),
            Some((Severity::Error, Confidence::High))
        );
    }

    #[test]
    fn escaped_string_reports_the_literal() {
        let f = crate::engine::scan_text("a.py", "re.compile(\"^[0-9a-f]\\\\{40\\\\}\\n\")\n");
        let f = f.iter().find(|f| f.code == "G3201").expect("finding");
        assert_eq!(f.start.column, 12);
    }
}
