//! Rules: registry, static metadata and version-aware fix templates. Rules are Rust
//! code (no DSL), one module per rule family `g31xx` to `g38xx` (arch §6.4).
//!
//! A rule sees one file at a time (`check_file`) and each of its execution
//! units (`check_unit`), and reports [`Hit`]s into a [`Sink`]. The engine turns
//! hits into [`Finding`]s: file positions, snippet, confidence adjustment, fix
//! selection by `min_git`, suppression and fingerprint.

use std::fmt;
use std::ops::Range;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::analyze::UnitFacts;
use crate::classify::FileKind;
use crate::discover::TreeFact;
use crate::engine::Sourced;
use crate::extract::Unit;
use crate::source::{Pos, Source};
use crate::version::GitVersion;

pub mod doc;
mod g31xx;
mod g32xx;
mod g33xx;
mod g34xx;
mod g35xx;
mod g36xx;
mod g37xx;
mod g38xx;
mod seq;
mod settings;
mod width;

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

/// `enforced`, …, `broken since 2.51`.
impl fmt::Display for PremiseStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PremiseStatus::AlreadyBroken { since } => write!(f, "broken since {since}"),
            s => f.write_str(s.as_str()),
        }
    }
}

/// What a rule does when the config says nothing about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultState {
    /// Runs and reports with its own severity.
    On,
    /// Runs, but reports only notes.
    Note,
    /// Does not run.
    Off,
}

impl DefaultState {
    pub fn as_str(self) -> &'static str {
        match self {
            DefaultState::On => "on",
            DefaultState::Note => "note",
            DefaultState::Off => "off",
        }
    }
}

impl fmt::Display for DefaultState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// Rule family: the second digit of the code (`G3xyy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    RefStorage,
    ObjectIds,
    DefaultBranch,
    Removed,
    Build,
    BareRepos,
    HashMismatch,
    Ecosystem,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Category::RefStorage => "Ref storage",
            Category::ObjectIds => "Object IDs",
            Category::DefaultBranch => "Default branch",
            Category::Removed => "Removed commands and features",
            Category::Build => "Building Git",
            Category::BareRepos => "Bare repositories",
            Category::HashMismatch => "Hash mismatch with a remote",
            Category::Ecosystem => "Ecosystem",
        }
    }
}

/// The upstream change a rule is about: an item of Git's BreakingChanges
/// document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeRef {
    /// What Git 3.0 does, as one sentence.
    pub text: &'static str,
    /// Section of BreakingChanges.adoc that lists it.
    pub url: &'static str,
}

/// The changes (research §2). Anchors checked on 2026-12-22; the document
/// has none per item.
pub mod change {
    use super::ChangeRef;

    const CHANGES: &str = "https://git-scm.com/docs/BreakingChanges#_changes";
    const REMOVALS: &str = "https://git-scm.com/docs/BreakingChanges#_removals";

    const fn change(text: &'static str) -> ChangeRef {
        ChangeRef { text, url: CHANGES }
    }

    const fn removal(text: &'static str) -> ChangeRef {
        ChangeRef {
            text,
            url: REMOVALS,
        }
    }

    pub const SHA256: ChangeRef = change("New repositories use SHA-256 object IDs.");
    pub const REFTABLE: ChangeRef = change("New repositories store refs in the reftable format.");
    pub const MAIN: ChangeRef = change("The first branch of a new repository is `main`.");
    pub const BARE: ChangeRef = change("`safe.bareRepository` defaults to `explicit`.");
    pub const RUST: ChangeRef = change("Building Git requires Rust.");
    pub const WHATCHANGED: ChangeRef = removal("`git whatchanged` is removed.");
    pub const PACK_REDUNDANT: ChangeRef = removal("`git pack-redundant` is removed.");
    pub const NAME_REV_STDIN: ChangeRef = removal("`git name-rev --stdin` is removed.");
    pub const GRAFTS: ChangeRef = removal("Grafts are removed.");
    pub const REMOTE_DIRS: ChangeRef =
        removal("Remotes in `.git/branches/` and `.git/remotes/` are no longer read.");
    pub const COMMENT_CHAR: ChangeRef =
        removal("`auto` is no longer a value of `core.commentChar` and `core.commentString`.");
    pub const SYMLINK_REFS: ChangeRef =
        removal("`core.preferSymlinkRefs` no longer has an effect.");
}

/// A fix suggestion that works from Git `min_git` on (arch §6.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixTemplate {
    pub id: &'static str,
    pub text: &'static str,
    pub replacement: Option<&'static str>,
    pub min_git: GitVersion,
}

impl FixTemplate {
    /// `any Git`, `Git 2.28+`.
    pub fn works_on(&self) -> String {
        let v = self.min_git;
        if v == ALL_GIT {
            "any Git".into()
        } else if v.patch == 0 {
            format!("Git {}.{}+", v.major, v.minor)
        } else {
            format!("Git {v}+")
        }
    }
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

/// `Example::path` of a rule about the directory tree: `text` lists files.
pub const TREE: &str = "(files in the tree)";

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
    /// `On` once its precision on real code is known (plan §7).
    pub default: DefaultState,
    pub change: ChangeRef,
    /// Markdown for `explain` and the docs page: what breaks and why, and
    /// what decides severity, confidence or silence. No headings; fixes,
    /// examples and status are rendered from their own fields.
    pub explain: &'static str,
    /// Best first; the engine picks the first that works on `min_git`.
    pub fixes: &'static [FixTemplate],
    pub premise: Premise,
    /// At least three that fire and three that do not.
    pub examples: &'static [Example],
}

impl RuleMeta {
    /// Is it about the directory tree, not about the text of files?
    pub fn reads_tree(&self) -> bool {
        self.examples.iter().any(|e| e.path == TREE)
    }

    pub fn category(&self) -> Category {
        match self.code.as_bytes().get(2) {
            Some(b'1') => Category::RefStorage,
            Some(b'2') => Category::ObjectIds,
            Some(b'3') => Category::DefaultBranch,
            Some(b'4') => Category::Removed,
            Some(b'5') => Category::Build,
            Some(b'6') => Category::BareRepos,
            Some(b'7') => Category::HashMismatch,
            _ => Category::Ecosystem,
        }
    }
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
    /// Settings from the shell files the script sources.
    pub sourced: &'a Sourced<'a>,
}

/// A rule implementation.
pub trait Rule: Send + Sync {
    fn meta(&self) -> &RuleMeta;
    /// Literal and whole-file checks. Spans are file byte offsets.
    fn check_file(&self, _file: &FileCtx<'_>, _sink: &mut Sink) {}
    /// Fact and sequence checks. Spans are region byte offsets.
    fn check_unit(&self, _file: &FileCtx<'_>, _unit: &UnitCtx<'_>, _sink: &mut Sink) {}
    /// Check of the directory tree, for rules with [`RuleMeta::reads_tree`].
    /// The hit is placed in a file the rule names.
    fn check_tree(&self, _root: &Path, _fact: &TreeFact) -> Option<TreeHit> {
        None
    }
    /// Texts (ASCII case-insensitive) that make a file worth reading for
    /// this rule, beyond [`crate::engine::DEFAULT_ANCHORS`].
    fn anchors(&self) -> &'static [&'static str] {
        &[]
    }
}

/// A result of a tree rule: a hit in the file `rel`.
pub struct TreeHit {
    pub rel: String,
    pub hit: Hit,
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
    /// Exclusive.
    pub end: Pos,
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
    &width::G3204,
    &width::G3205,
    &width::G3206,
    &width::G3207,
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
    &g36xx::G3602,
    &g37xx::G3701,
    &g37xx::G3702,
    &g38xx::G3801,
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
        let mut wrong = Vec::new();
        for r in RULES {
            let m = r.meta();
            for fires in [true, false] {
                let n = m.examples.iter().filter(|e| e.fires == fires).count();
                assert!(n >= 3, "{}: {n} examples with fires={fires}", m.code);
            }
            for e in m.examples {
                let hit = crate::engine::scan_example(e)
                    .iter()
                    .any(|f| f.code == m.code);
                if hit != e.fires {
                    wrong.push(format!("{} fires={hit}: {}: {}", m.code, e.path, e.text));
                }
            }
            assert!(
                m.explain.len() > 60 && !m.explain.contains('#') && m.change.text.ends_with('.'),
                "{}: explain or change text",
                m.code
            );
            if let Premise::NotApplicable(why) = m.premise {
                assert!(why.len() > 20, "{}: justify the n/a premise", m.code);
                let na = premises.join(format!("{}.na", m.code));
                assert!(na.is_file(), "{}", na.display());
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
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A fix must not claim to work on a Git that lacks what it uses.
    #[test]
    fn fix_floors_match_the_feature_table() {
        use crate::version::Feature::*;
        let needles = [
            ("replace --convert-graft-file", ReplaceConvertGraftFile),
            ("branch --show-current", BranchShowCurrent),
            ("init --object-format", InitObjectFormat),
            ("init -b", InitInitialBranch),
            ("--initial-branch", InitInitialBranch),
            ("name-rev --annotate-stdin", NameRevAnnotateStdin),
            ("ls-remote --show-object-format", LsRemoteShowObjectFormat),
            ("rev-parse --show-object-format", RevParseShowObjectFormat),
            ("--ref-format", InitRefFormat),
            ("--ref-storage-format", RefStorageFormatFlag),
        ];
        let mut used = 0;
        for r in RULES {
            let m = r.meta();
            let mut ids = HashSet::new();
            for f in m.fixes {
                assert!(ids.insert(f.id), "{}: duplicate fix {}", m.code, f.id);
                for (n, feature) in needles {
                    if f.text.contains(n) {
                        used += 1;
                        let min = feature.min_git();
                        assert!(f.min_git >= min, "{} {}: {n} needs {min}", m.code, f.id);
                    }
                }
            }
        }
        assert!(used >= 8, "needles no longer match the fix texts: {used}");
    }

    #[test]
    fn fix_floor_text() {
        let f = |min_git| FixTemplate {
            id: "x",
            text: "x",
            replacement: None,
            min_git,
        };
        assert_eq!(f(ALL_GIT).works_on(), "any Git");
        assert_eq!(f(GitVersion::new(2, 28, 0)).works_on(), "Git 2.28+");
        assert_eq!(f(GitVersion::new(2, 28, 1)).works_on(), "Git 2.28.1+");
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
            (
                "a.ps1",
                "git whatchanged `\n  -p\nGet-Content .git/ORIG_HEAD\n",
                &["G3401", "G3105"],
            ),
            (
                "Makefile",
                "x:\n\t@git whatchanged; \\\n\t cat .git/ORIG_HEAD\n",
                &["G3401", "G3105"],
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
