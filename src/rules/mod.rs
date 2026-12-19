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
    fn meta(&self) -> &'static RuleMeta;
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
    /// Other places that explain the finding (e.g. the culprit `git init`).
    pub related: Vec<(At, String)>,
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
pub static RULES: &[&dyn Rule] = &[];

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

    #[test]
    fn confidence_lowers_to_floor() {
        assert_eq!(Confidence::High.lower(1), Confidence::Medium);
        assert_eq!(Confidence::High.lower(5), Confidence::Low);
        assert_eq!(Confidence::Medium.lower(0), Confidence::Medium);
        assert!(Severity::Error > Severity::Warning);
    }
}
