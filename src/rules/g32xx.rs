//! G32xx: object IDs. Git 3.0 creates SHA-256 repositories, whose object IDs
//! are 64 hex digits, and whose well-known IDs (null, empty tree, empty
//! blob) differ from SHA-1's.
//!
//! Literal rules. They read string and regex literals in source code, and
//! the text outside comments of YAML scalars, Dockerfiles and gitconfig.
//! In shell (scripts, `run:` steps, `RUN`, recipes, PowerShell) the pattern rules
//! G3201/G3202 read only the arguments of `grep`/`egrep`/`sed`/`awk`/`perl`
//! and the right side of `[[ x =~ re ]]`, in PowerShell the regexes given to
//! `-match`, `-replace`, `-split`, `Select-String` and `[regex]`, so `echo '[0-9a-f]{40}'` stays
//! silent. G3203 reads all shell text outside comments: its IDs are values,
//! compared with `[`, `case` and `git` arguments in hooks and CI.

use std::ops::Range;

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FileCtx, FixTemplate, Hit, Premise,
    PremiseStatus, Rule, RuleMeta, Severity, Sink, UnitCtx, change,
};
use crate::analyze::{CommandCall, Facts, analyze_region, code_literals, program, pwsh_text};
use crate::classify::{CodeLang, FileKind};
use crate::extract::{Lang, extract};

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git: ALL_GIT,
    }
}

/// Programs whose arguments are patterns (spec: G32xx literal rules).
const PATTERN_PROGRAMS: &[&str] = &[
    "grep", "egrep", "sed", "gsed", "awk", "gawk", "mawk", "nawk", "perl",
];

fn is_shell(lang: Lang) -> bool {
    matches!(lang, Lang::Sh | Lang::Pwsh | Lang::Cmd)
}

/// A rule over the literal text of one file.
pub(super) struct LiteralRule {
    meta: RuleMeta,
    /// Cheap whole-file test: skip the file unless one of these occurs
    /// (ASCII case-insensitive).
    needles: &'static [&'static str],
    /// Shell is read only through pattern arguments (G3201/G3202), not as
    /// raw text (G3203).
    patterns_only: bool,
    check: fn(&FileCtx<'_>, &str, &mut Vec<Found>),
}

/// A match inside one piece of text.
struct Found {
    range: Range<usize>,
    message: String,
    minus: u8,
    fix: Option<&'static str>,
    severity: Option<Severity>,
}

impl LiteralRule {
    fn wanted(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        self.needles.iter().any(|n| lower.contains(n))
    }

    /// Run the check on `text` and place each match with `at`.
    fn run(
        &self,
        file: &FileCtx<'_>,
        text: &str,
        sink: &mut Sink,
        at: impl Fn(Range<usize>) -> At,
    ) {
        let mut found = Vec::new();
        (self.check)(file, text, &mut found);
        for f in found {
            sink.push(Hit {
                code: self.meta.code,
                at: at(f.range),
                message: f.message,
                minus: f.minus,
                fix: f.fix,
                related: Vec::new(),
                severity: f.severity,
            });
        }
    }
}

impl Rule for LiteralRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_file(&self, file: &FileCtx<'_>, sink: &mut Sink) {
        let text = &file.source.text;
        if !self.wanted(text) {
            return;
        }
        // Shell text that only prints a well-known ID (G3203).
        let data = if self.patterns_only || matches!(file.kind, FileKind::Code(_)) {
            Vec::new()
        } else {
            printed(file)
        };
        match file.kind {
            FileKind::Code(lang) => {
                for l in code_literals(lang, text) {
                    self.run(file, &l.text, sink, |r| {
                        At::File(match l.base {
                            Some(b) => b + r.start..b + r.end,
                            None => l.span.clone(),
                        })
                    });
                }
            }
            FileKind::Docs => {}
            kind => {
                // Shell regions are read by `check_unit` instead.
                let shell: Vec<Range<usize>> = if self.patterns_only {
                    extract(kind, file.source)
                        .regions()
                        .filter(|r| is_shell(r.lang))
                        .map(|r| r.map.to_file_range(0..r.text.len()))
                        .collect()
                } else {
                    Vec::new()
                };
                let lines = match kind {
                    // comments and quotes that span lines
                    FileKind::Pwsh => pwsh_text(text).map(|t| without(text, &t.comments)),
                    _ => None,
                };
                let lines = lines.unwrap_or_else(|| uncommented(text, kind == FileKind::GitConfig));
                for line in lines {
                    for r in outside(line, &shell) {
                        let base = r.start;
                        let from = sink.hits.len();
                        self.run(file, &text[r], sink, |m| {
                            At::File(base + m.start..base + m.end)
                        });
                        for (_, hit) in &mut sink.hits[from..] {
                            if let At::File(s) = &hit.at
                                && data.iter().any(|d| d.start <= s.start && s.end <= d.end)
                            {
                                hit.severity = Some(Severity::Warning);
                            }
                        }
                    }
                }
            }
        }
    }

    fn check_unit(&self, file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink) {
        if !self.patterns_only || matches!(file.kind, FileKind::Code(_) | FileKind::Docs) {
            return;
        }
        for (i, (region, facts)) in unit
            .unit
            .regions
            .iter()
            .zip(&unit.facts.regions)
            .enumerate()
        {
            if !is_shell(region.lang) || !self.wanted(&region.text) {
                continue;
            }
            let pieces = facts
                .commands
                .iter()
                .filter_map(pattern_args)
                .chain(facts.matches.iter().map(|w| w.span.clone()));
            for span in pieces {
                let Some(text) = region.text.get(span.clone()) else {
                    continue;
                };
                self.run(file, text, sink, |m| At::Region {
                    region: i,
                    span: span.start + m.start..span.start + m.end,
                });
            }
        }
    }
}

/// Commands that compare or look up the value they are given.
const EVALUATORS: &[&str] = &[
    "test", "[", "expr", "sh", "bash", "dash", "zsh", "ksh", "eval", "ssh", "xargs", "find", "tr",
    "case", "trap",
];

fn uses_values(program: &str) -> bool {
    program == "git" || EVALUATORS.contains(&program) || PATTERN_PROGRAMS.contains(&program)
}

/// PowerShell commands that only print. `Write-Output` gives a value.
const PWSH_PRINT: &[&str] = &[
    "Write-Host",
    "Write-Verbose",
    "Write-Debug",
    "Write-Information",
    "Write-Warning",
    "Write-Error",
];

/// Programs run as `git <name>` that are not part of Git.
const EXTERNAL_SUBS: &[&str] = &["lfs", "annex", "crypt", "secret", "flow", "town"];

/// File ranges of shell text that is only data, so a wrong ID in it breaks
/// nothing by itself: arguments of `echo` and `printf` (unless piped on),
/// here-documents, and longer texts handed to a function or tool that is not
/// known to evaluate them (`test_expect_success '…'`, `log "… 0000 …"`).
fn printed(file: &FileCtx<'_>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for unit in extract(file.kind, file.source).units {
        for region in unit.regions.iter().filter(|r| r.lang == Lang::Pwsh) {
            for c in &analyze_region(region).commands {
                let name = c.argv.first().and_then(|w| w.text.as_deref());
                if name.is_some_and(|n| PWSH_PRINT.iter().any(|p| n.eq_ignore_ascii_case(p))) {
                    out.push(region.map.to_file_range(c.span.clone()));
                }
            }
        }
        for region in unit.regions.iter().filter(|r| r.lang == Lang::Sh) {
            let facts = analyze_region(region);
            // `echo "$(git diff <id>)"`: the inner command does use it
            let used: Vec<Range<usize>> = facts
                .commands
                .iter()
                .filter(|c| program(c).is_some_and(|(n, _)| uses_values(n)))
                .map(|c| c.span.clone())
                .collect();
            let mut add = |r: Range<usize>| {
                let inner: Vec<_> = used
                    .iter()
                    .filter(|u| r.start < u.start && u.end <= r.end)
                    .cloned()
                    .collect();
                for part in outside(r, &inner) {
                    out.push(region.map.to_file_range(part));
                }
            };
            for c in &facts.commands {
                let Some((name, args)) = program(c) else {
                    continue;
                };
                if matches!(name, "echo" | "printf" | "print") {
                    if !consumed(&region.text, c, &facts) {
                        add(c.span.clone());
                    }
                } else if !uses_values(name) {
                    args.iter()
                        .filter(|w| w.display().trim().contains(char::is_whitespace))
                        .for_each(|w| add(w.span.clone()));
                }
            }
            here_docs(&region.text).into_iter().for_each(&mut add);
        }
    }
    out
}

/// The output of `c` is piped into something that reads the ID: any command
/// but an external `git <name>`, which has its own idea of a null ID.
fn consumed(text: &str, c: &CommandCall, facts: &Facts) -> bool {
    let rest = text.get(c.span.end..).unwrap_or("").trim_start();
    if !rest.starts_with('|') || rest.starts_with("||") {
        return false;
    }
    let next = facts
        .commands
        .iter()
        .position(|n| n.span.start >= c.span.end);
    let git = next.and_then(|n| facts.git_calls.iter().find(|g| g.command == n));
    !git.and_then(|g| g.sub_text())
        .is_some_and(|s| EXTERNAL_SUBS.contains(&s))
}

/// Lines of here-documents that a git command does not read and that do not
/// look like a script being written (`[ "$old" = 0000… ]`).
fn here_docs(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    // delimiter, and whether git reads the text
    let mut open: Option<(&str, bool)> = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let at = pos..pos + line.len();
        pos = at.end;
        let bare = line.trim();
        if let Some((end, git)) = open {
            let script = ["[ ", "==", " = ", "!=", "case "]
                .iter()
                .any(|s| line.contains(s));
            if bare == end {
                open = None;
            } else if !git && !script {
                out.push(at);
            }
            continue;
        }
        let Some((before, after)) = line.split_once("<<") else {
            continue;
        };
        let word = after.trim_start_matches('-').trim_start();
        let word = word.trim_start_matches(['\'', '"', '\\']);
        let end = word
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(word.len());
        if end > 0 && !word.starts_with(|c: char| c.is_ascii_digit()) {
            open = Some((
                &word[..end],
                before.contains("git ") || after.contains("git "),
            ));
        }
    }
    out
}

/// Region bytes from the first to the last argument of a pattern program.
fn pattern_args(c: &CommandCall) -> Option<Range<usize>> {
    let (name, args) = program(c)?;
    if !PATTERN_PROGRAMS.contains(&name) {
        return None;
    }
    Some(args.first()?.span.start..args.last()?.span.end)
}

/// Parts of `r` outside every range of `holes`.
fn outside(r: Range<usize>, holes: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = vec![r];
    for h in holes {
        out = out
            .into_iter()
            .flat_map(|p| {
                if h.end <= p.start || h.start >= p.end {
                    return vec![p];
                }
                [p.start..h.start.max(p.start), h.end.min(p.end)..p.end]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .collect();
    }
    out
}

/// Per line, the parts outside `comments` (in order).
pub(super) fn without(text: &str, comments: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut add = |from: usize, to: usize| {
        let mut at = from;
        for line in text[from..to].split_inclusive('\n') {
            out.push(at..at + line.len());
            at += line.len();
        }
    };
    let mut from = 0;
    for c in comments {
        add(from, c.start.max(from));
        from = c.end.max(from);
    }
    add(from, text.len());
    out
}

/// Per line, the part before a `#` comment (`;` too in gitconfig). A `#`
/// starts a comment at the start of a line or after whitespace, outside
/// quotes: `$#`, `${#x}` and `a#b` do not. Quotes are tracked per line.
pub(super) fn uncommented(text: &str, semicolon: bool) -> Vec<Range<usize>> {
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
        default: DefaultState::On,
        change: change::SHA256,
        explain: "SHA-256 object IDs have 64 hex digits, so a pattern for exactly 40 rejects them. This matters where IDs from new repositories reach the pattern; a check of IDs from a SHA-1-only service is safe to ignore.\n\n\
                  In shell, only the arguments of `grep`, `sed`, `awk` and `perl` and the right side of `[[ =~ ]]` are read as patterns. In PowerShell, these are `-match`, `-replace`, `-split`, `switch -Regex`, `Select-String`, `[regex]` and `ValidatePattern`.",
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
            Example::fires("a.sh", "perl -ne 'print if /^[0-9a-f]{40}$/' refs\n"),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\nenv:\n  OID_RE: '^[0-9a-f]{40}$'\njobs:\n  a:\n    steps:\n      - run: true\n",
            ),
            Example::fires(
                "a.ps1",
                "if ($rev -match '^[0-9a-f]{40}$') { git show $rev }\n",
            ),
            Example::fires(
                "a.ps1",
                "git log | Select-String -Pattern 'commit ([0-9a-f]{40})'\n",
            ),
            Example::fires(
                "Makefile",
                "x:\n\tgit rev-parse HEAD | grep -E '^[0-9a-f]{40}$$'\n",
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
            Example::silent("a.sh", "echo '[0-9a-f]{40}'\n"),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - run: echo 'ids match [0-9a-f]{40}' > note.txt\n",
            ),
            Example::silent(
                "a.ps1",
                "if ($rev -match '^([0-9a-f]{40}|[0-9a-f]{64})$') { git show $rev }\n",
            ),
            Example::silent(
                "a.ps1",
                "Write-Host '[0-9a-f]{40}' # -match '[0-9a-f]{40}'\n",
            ),
            Example::silent("Makefile", "x:\n\t@echo '[0-9a-f]{40}'\n"),
        ],
    },
    needles: &["{40"],
    patterns_only: true,
    check: |file, t, out| {
        let runs = hex_runs(t, is_ruby(file.kind));
        if admits_64(&runs) {
            return;
        }
        for r in runs.into_iter().filter(|r| r.lo == 40 && r.hi == Some(40)) {
            let pat = &t[r.range.clone()];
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
        default: DefaultState::On,
        change: change::SHA256,
        explain: "SHA-256 object IDs have 64 hex digits, so a pattern for an abbreviated or full ID that stops at 40 rejects full IDs, or cuts them when it is not anchored.\n\n\
                  In shell, only the arguments of `grep`, `sed`, `awk` and `perl` and the right side of `[[ =~ ]]` are read as patterns. In PowerShell, these are `-match`, `-replace`, `-split`, `switch -Regex`, `Select-String`, `[regex]` and `ValidatePattern`.",
        fixes: &[fix(
            "max-64",
            "raise the upper bound to 64: `[0-9a-f]{7,64}`",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.py", "REV = re.compile(r\"\\b[0-9a-f]{7,40}\\b\")\n"),
            Example::fires("a.js", "const rev = /^[0-9a-fA-F]{4,40}$/;\n"),
            Example::fires("a.sh", "git log --oneline | grep -oE '^[0-9a-f]{7,40}'\n"),
            Example::fires("a.sh", "sudo sed -n '/^[0-9a-f]\\{7,40\\}$/p' revs\n"),
            Example::fires("a.sh", "git log | awk '$1 ~ /^[0-9a-f]{7,40}$/'\n"),
            Example::fires("a.py", "REV = \"[0-9a-f]\\\\{7,40\\\\}\"\n"),
            Example::fires(
                "a.ps1",
                "$ok = [regex]::IsMatch($rev, '^[0-9a-f]{7,40}$')\n",
            ),
            Example::fires(
                "Makefile",
                "x:\n\t@echo $(REV) | grep -Eq '^[0-9a-f]{7,40}$$'\n",
            ),
            Example::silent("a.py", "REV = re.compile(r\"\\b[0-9a-f]{7,64}\\b\")\n"),
            Example::silent(
                "a.py",
                "REV = re.compile(r\"[0-9a-f]{40}\")  # G3201, not this rule\n",
            ),
            Example::silent("a.py", "N = re.compile(r\"[0-9]{1,40}\")\n"),
            Example::silent("a.sh", "# matches [0-9a-f]{7,40}\ngit log\n"),
            Example::silent("a.sh", "printf '%s\\n' '[0-9a-f]{7,40}' >> patterns.txt\n"),
            Example::silent("a.sh", "expr \"$r\" : '[0-9a-f]\\{7,40\\}$'\n"),
            Example::silent("a.ps1", "$ok = $rev -match '^[0-9a-f]{7,64}$'\n"),
        ],
    },
    needles: &[",40}", ",40\\"],
    patterns_only: true,
    check: |file, t, out| {
        let runs = hex_runs(t, is_ruby(file.kind));
        if admits_64(&runs) {
            return;
        }
        for r in runs.into_iter().filter(|r| r.lo < 40 && r.hi == Some(40)) {
            let pat = &t[r.range.clone()];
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

/// A 40-digit ID that is not a well-known one.
fn other_sha1(lower: &[u8]) -> bool {
    lower
        .split(|c| !c.is_ascii_hexdigit())
        .any(|run| run.len() == 40 && !WELL_KNOWN.iter().any(|w| w.sha1.as_bytes() == run))
}

pub(super) static G3203: LiteralRule = LiteralRule {
    meta: RuleMeta {
        code: "G3203",
        slug: "sha1-well-known-oid",
        title: "hard-coded SHA-1 object ID",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::SHA256,
        explain: "The null object ID, the empty tree and the empty blob have other values in SHA-256 repositories, so comparisons with the SHA-1 values never match, and commands given them fail.\n\n\
                  The severity is `error` in hooks, CI files, Dockerfiles and shell, and `warning` elsewhere, also for shell text that is only printed or passed on (`echo`, here-documents). 40 zeros in a file that never mentions git lower the confidence, and so does a literal that also holds another SHA-1 ID: that is sample output.",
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
            Example::fires(
                "a.ps1",
                "if ($old -eq '0000000000000000000000000000000000000000') { git log }\n",
            ),
            Example::silent(
                "a.sh",
                "zero=$(git hash-object --stdin </dev/null | tr '0-9a-f' '0')\n[ \"$old\" = \"$zero\" ]\n",
            ),
            Example::silent(
                "a_test.go",
                "in := \"diff --git a/f b/f\\nindex 0000000000000000000000000000000000000000..3ceaab5442b64a0c2b33dd25fae67ccdb4fd1ea8\"\n",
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
            Example::silent(
                "a.ps1",
                "<#\n Example: e83c5163316f89bfbde7d9ab23ca2e25604af290\n#>\ngit log\n",
            ),
        ],
    },
    needles: &[
        "0000000000000000000000000000000000000000",
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    ],
    patterns_only: false,
    check: |file, t, out| {
        let lower = t.to_ascii_lowercase();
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
                // next to a real SHA-1 ID: sample output, bound to SHA-1 anyway
                let code = matches!(file.kind, FileKind::Code(_));
                let minus = minus + if code && other_sha1(b) { 2 } else { 0 };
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

    #[test]
    fn printed_ids_are_warnings() {
        let z = "0".repeat(40);
        let sev = |path: &str, t: &str| -> Vec<Severity> {
            crate::engine::scan_text(path, &t.replace("ZERO", &z))
                .iter()
                .filter(|f| f.code == "G3203")
                .map(|f| f.severity)
                .collect()
        };
        for t in [
            "echo \"refs/heads/main main x ZERO\" | git lfs pre-push origin url\n",
            "printf 'blob %s\\n' ZERO > git.txt\n",
            "cat >expect <<-EOF &&\n\tZERO missing\n\tEOF\ngit cat-file --batch-check\n",
            "test_expect_success 'no such object' 'gitweb_run \"p=.git;h=ZERO\"'\n",
        ] {
            assert_eq!(sev("a.sh", t), [Severity::Warning], "{t}");
        }
        for t in [
            "z40=ZERO # git\n",
            "echo \"changed: $(git diff --name-only ZERO HEAD)\"\n",
            "[ \"$(git rev-parse x)\" = ZERO ]\n",
            "case $old in ZERO) git log ;; esac\n",
            "echo \"ZERO $new refs/heads/x\" | .git/hooks/post-receive\n",
            "echo \"create refs/heads/x ZERO\" | git update-ref --stdin\n",
            "git update-ref --stdin <<EOF\ndelete refs/x ZERO\nEOF\n",
            "cat > .git/hooks/pre-push <<'EOF'\n[ $sha = ZERO ] && exit 0\nEOF\n",
            "assert_ne \"$(git rev-parse x)\" ZERO\n",
            "sh -c 'test $(git rev-parse x) = ZERO'\n",
        ] {
            assert_eq!(sev("a.sh", t), [Severity::Error], "{t}");
        }
        let ci = "on: push\njobs:\n  a:\n    if: github.event.before != 'ZERO'\n    steps:\n      - run: echo \"ZERO is git's null ID\"\n";
        assert_eq!(
            sev(".github/workflows/a.yml", ci),
            [Severity::Error, Severity::Warning]
        );
    }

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
    fn shell_patterns_are_placed_and_limited() {
        let cols = |path: &str, text: &str| -> Vec<(u32, u32)> {
            crate::engine::scan_text(path, text)
                .into_iter()
                .filter(|f| f.code == "G3201")
                .map(|f| (f.start.line, f.start.column))
                .collect()
        };
        assert_eq!(
            cols("a.sh", "[[ $s =~ ^[0-9a-f]{40}$ ]]\necho [0-9a-f]{40}\n"),
            [(1, 11)]
        );
        assert_eq!(
            cols(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - run: |\n          echo [0-9a-f]{40}\n          grep -x '[0-9a-f]{40}' ids\n"
            ),
            [(7, 20)]
        );
        // a 64-digit alternative in another argument of the same command
        assert!(cols("a.sh", "grep -e '^[0-9a-f]{40}$' -e '^[0-9a-f]{64}$' ids\n").is_empty());
        assert_eq!(outside(0..10, &[2..4, 8..20]), [0..2, 4..8]);
    }

    #[test]
    fn escaped_string_reports_the_literal() {
        let f = crate::engine::scan_text("a.py", "re.compile(\"^[0-9a-f]\\\\{40\\\\}\\n\")\n");
        let f = f.iter().find(|f| f.code == "G3201").expect("finding");
        assert_eq!(f.start.column, 12);
    }
}
