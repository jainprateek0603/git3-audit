//! Rules: registry, static metadata and version-aware fix templates. Rules are Rust
//! code (no DSL), one module per rule family `g31xx` to `g38xx` (arch §6.4).
//!
//! A rule sees one file at a time (`check_file`) and each of its execution
//! units (`check_unit`), and reports [`Hit`]s into a [`Sink`]. The engine turns
//! hits into [`Finding`]s: file positions, snippet, confidence adjustment, fix
//! selection by `min_git`, suppression and fingerprint.

use std::fmt;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::analyze::UnitFacts;
use crate::classify::FileKind;
use crate::extract::Unit;
use crate::source::{Pos, Source};
use crate::version::GitVersion;

mod g31xx;
mod g32xx;
mod g33xx;
mod g34xx;
mod g35xx;
mod g36xx;
mod g37xx;
mod seq;
mod settings;

/// Impact if the finding is true. Ordered: `Note < Warning < Error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Note,
    Warning,
    Error,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Note => "note",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Probability that the finding is true (ADR-10). Ordered: `Low < Medium < High`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

impl Confidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Confidence::Low => "low",
            Confidence::Medium => "medium",
            Confidence::High => "high",
        }
    }

    /// One step lower per `steps` (floor `Low`).
    pub fn lower(self, steps: u8) -> Confidence {
        let v = (self as u8).saturating_sub(steps);
        match v {
            0 => Confidence::Low,
            1 => Confidence::Medium,
            _ => Confidence::High,
        }
    }
}

impl fmt::Display for Confidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// State of the upstream change a rule is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PremiseStatus {
    /// Behaviour of `WITH_BREAKING_CHANGES` builds today.
    Enforced,
    /// Listed in BreakingChanges.adoc, not yet in code.
    Announced,
    /// Discussed upstream, not yet accepted.
    Proposed,
    /// Already broken since a release.
    AlreadyBroken { since: &'static str },
}

impl PremiseStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PremiseStatus::Enforced => "enforced",
            PremiseStatus::Announced => "announced",
            PremiseStatus::Proposed => "proposed",
            PremiseStatus::AlreadyBroken { .. } => "already-broken",
        }
    }
}

/// A fix suggestion that works from Git `min_git` on (arch §6.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixTemplate {
    pub id: &'static str,
    pub text: &'static str,
    pub replacement: Option<&'static str>,
    pub min_git: GitVersion,
}

/// `min_git` of a fix that works on every Git still in use.
pub const ALL_GIT: GitVersion = GitVersion::new(1, 0, 0);

/// Proof that the 3.0 behaviour a rule relies on is real (ADR-09).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Premise {
    /// `premises/<code>.sh`.
    Script,
    /// No runtime premise, and why.
    NotApplicable(&'static str),
}

/// A one-file input the rule must (or must not) report. Run by the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Example {
    /// File name, which decides how the text is read.
    pub path: &'static str,
    pub text: &'static str,
    pub fires: bool,
}

impl Example {
    pub const fn fires(path: &'static str, text: &'static str) -> Example {
        Example {
            path,
            text,
            fires: true,
        }
    }

    pub const fn silent(path: &'static str, text: &'static str) -> Example {
        Example {
            path,
            text,
            fires: false,
        }
    }
}

/// Static description of a rule.
#[derive(Debug)]
pub struct RuleMeta {
    pub code: &'static str,
    pub slug: &'static str,
    pub title: &'static str,
    pub status: PremiseStatus,
    pub severity: Severity,
    pub confidence: Confidence,
    /// Best first; the engine picks the first that works on `min_git`.
    pub fixes: &'static [FixTemplate],
    pub premise: Premise,
    /// At least three that fire and three that do not.
    pub examples: &'static [Example],
}

/// What a rule sees of one file.
pub struct FileCtx<'a> {
    pub rel: &'a str,
    pub kind: FileKind,
    pub source: &'a Source,
}

/// One execution unit and its facts.
pub struct UnitCtx<'a> {
    pub unit: &'a Unit,
    pub facts: &'a UnitFacts,
}

/// A rule implementation.
pub trait Rule: Send + Sync {
    fn meta(&self) -> &RuleMeta;
    /// Literal and whole-file checks. Spans are file byte offsets.
    fn check_file(&self, _file: &FileCtx<'_>, _sink: &mut Sink) {}
    /// Fact and sequence checks. Spans are region byte offsets.
    fn check_unit(&self, _file: &FileCtx<'_>, _unit: &UnitCtx<'_>, _sink: &mut Sink) {}
}

/// Where a hit is: file bytes, or bytes of one region of the current unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    File(Range<usize>),
    Region { region: usize, span: Range<usize> },
}

/// One raw result of a rule, before the engine adds positions and policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub code: &'static str,
    pub at: At,
    pub message: String,
    /// Confidence steps to subtract (degraded fact, dynamic word, maybe-same-dir).
    pub minus: u8,
    /// Fix (`FixTemplate::id`) that suits this hit best, if it works on
    /// `min_git`; otherwise the first one that does.
    pub fix: Option<&'static str>,
    /// Other places that explain the finding (e.g. the culprit `git init`).
    pub related: Vec<(At, String)>,
    /// Replaces the rule's default severity for this hit (G3203: error in
    /// hooks and CI, warning elsewhere). Config overrides still win.
    pub severity: Option<Severity>,
}

/// Collects hits of every rule for one file.
#[derive(Debug, Default)]
pub struct Sink {
    pub(crate) hits: Vec<(Option<usize>, Hit)>,
    pub(crate) unit: Option<usize>,
}

impl Sink {
    pub fn push(&mut self, hit: Hit) {
        self.hits.push((self.unit, hit));
    }
}

/// A rule over one unit's facts.
struct FactRule {
    meta: RuleMeta,
    check: fn(&UnitCtx<'_>, &mut Out<'_>),
}

impl Rule for FactRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_unit(&self, _file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink) {
        (self.check)(
            unit,
            &mut Out {
                code: self.meta.code,
                sink,
            },
        );
    }
}

/// Where a [`FactRule`] reports.
struct Out<'a> {
    code: &'static str,
    sink: &'a mut Sink,
}

impl Out<'_> {
    fn hit(
        &mut self,
        region: usize,
        span: &Range<usize>,
        message: String,
        minus: u8,
        fix: Option<&'static str>,
    ) {
        let span = span.clone();
        self.hit_at(At::Region { region, span }, message, minus, fix);
    }

    fn hit_at(&mut self, at: At, message: String, minus: u8, fix: Option<&'static str>) {
        self.sink.push(Hit {
            code: self.code,
            at,
            message,
            minus,
            fix,
            related: Vec::new(),
            severity: None,
        });
    }
}

/// A rule result placed in a file, after policy (arch §7 JSON `findings[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub code: &'static str,
    pub slug: &'static str,
    pub title: &'static str,
    pub severity: Severity,
    pub confidence: Confidence,
    pub status: PremiseStatus,
    pub path: String,
    pub start: Pos,
    /// Exclusive end (column one past the last code point).
    pub end: Pos,
    pub message: String,
    pub snippet: Snippet,
    pub fix: Option<FixTemplate>,
    pub also: Vec<FixTemplate>,
    pub related: Vec<Related>,
    pub fingerprint: String,
}

impl Finding {
    /// Report order: path, position, rule.
    pub fn sort_key(&self) -> (&str, Pos, &str) {
        (&self.path, self.start, self.code)
    }
}

/// Whole source lines around a finding, and the finding's byte span in them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    /// 1-based number of the first line of `text`.
    pub line: u32,
    pub text: String,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    pub path: String,
    pub start: Pos,
    pub message: String,
}

/// Upstream inputs the rules were checked against (arch §5.4).
#[derive(Debug, Clone, Copy)]
pub struct Snapshot {
    /// git-next tag the premises run on.
    pub git_next: &'static str,
    /// `Documentation/BreakingChanges.adoc` blob, once pinned (M2).
    pub breaking_changes_blob: Option<&'static str>,
}

pub const RULES_SNAPSHOT: Snapshot = Snapshot {
    git_next: "v2.98.0-rc1",
    breaking_changes_blob: None,
};

/// All rules, in code order. Explicit: no link-time registration.
pub static RULES: &[&dyn Rule] = &[
    &g31xx::G3101,
    &g31xx::G3102,
    &g31xx::G3103,
    &g31xx::G3104,
    &g31xx::G3105,
    &g32xx::G3201,
    &g32xx::G3202,
    &g32xx::G3203,
    &g33xx::G3301,
    &g34xx::G3401,
    &g34xx::G3402,
    &g34xx::G3403,
    &g34xx::G3404,
    &g34xx::G3405,
    &g34xx::G3406,
    &g34xx::G3407,
    &g35xx::G3501,
    &g36xx::G3601,
    &g37xx::G3701,
    &g37xx::G3702,
];

/// Look a rule up by code or slug (case-insensitive code).
pub fn find<'r>(rules: &[&'r dyn Rule], id: &str) -> Option<&'r dyn Rule> {
    rules
        .iter()
        .copied()
        .find(|r| r.meta().code.eq_ignore_ascii_case(id) || r.meta().slug == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_ids_are_unique() {
        let mut seen = HashSet::new();
        for r in RULES {
            let m = r.meta();
            assert!(seen.insert(m.code), "duplicate code {}", m.code);
            assert!(seen.insert(m.slug), "duplicate slug {}", m.slug);
        }
    }

    /// Definition of done for a rule (plan §5): examples behave, the premise
    /// exists, fixes are usable from the default `min_git` on.
    #[test]
    fn rules_are_complete() {
        let premises = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("premises");
        for r in RULES {
            let m = r.meta();
            for fires in [true, false] {
                let n = m.examples.iter().filter(|e| e.fires == fires).count();
                assert!(n >= 3, "{}: {n} examples with fires={fires}", m.code);
            }
            for e in m.examples {
                let hit = crate::engine::scan_text(e.path, e.text)
                    .iter()
                    .any(|f| f.code == m.code);
                assert_eq!(hit, e.fires, "{}: {}: {}", m.code, e.path, e.text);
            }
            let script = premises.join(format!("{}.sh", m.code));
            assert_eq!(
                script.is_file(),
                m.premise == Premise::Script,
                "{}",
                script.display()
            );
            assert!(
                m.fixes
                    .iter()
                    .any(|f| f.min_git <= crate::version::DEFAULT_MIN_GIT),
                "{}: no fix for the default min_git",
                m.code
            );
        }
    }

    #[test]
    fn fix_follows_the_access() {
        let fix = |t: &str| crate::engine::scan_text("a.sh", t)[0].fix.unwrap().id;
        assert_eq!(fix("cat .git/refs/heads/x\n"), "rev-parse");
        assert_eq!(fix("[ -f .git/refs/heads/x ]\n"), "show-ref");
        assert_eq!(fix("ls .git/refs/heads\n"), "for-each-ref");
        assert_eq!(fix("cat .git/logs/HEAD\n"), "reflog");
        assert_eq!(fix("rm .git/refs/heads/x\n"), "delete");
        assert_eq!(fix("git name-rev --stdin\n"), "detect", "2.25 < 2.36");
    }

    #[test]
    fn rules_reach_every_file_kind() {
        for (path, text, codes) in [
            (
                ".github/workflows/ci.yml",
                "jobs:\n  a:\n    steps:\n      - run: cat .git/HEAD\n",
                &["G3103"][..],
            ),
            (
                "Dockerfile",
                "FROM a\nRUN git whatchanged && \\\n  cat .git/ORIG_HEAD\n",
                &["G3401", "G3105"],
            ),
            ("Jenkinsfile", "sh 'git name-rev --stdin < x'\n", &["G3403"]),
            (
                ".gitconfig",
                "[alias]\n\tw = !git whatchanged\n",
                &["G3401"],
            ),
        ] {
            let f = crate::engine::scan_text(path, text);
            let got: Vec<_> = f.iter().map(|f| f.code).collect();
            assert_eq!(got, codes, "{path}");
        }
    }

    #[test]
    fn confidence_lowers_to_floor() {
        assert_eq!(Confidence::High.lower(1), Confidence::Medium);
        assert_eq!(Confidence::High.lower(5), Confidence::Low);
        assert_eq!(Confidence::Medium.lower(0), Confidence::Medium);
        assert!(Severity::Error > Severity::Warning);
    }
}
