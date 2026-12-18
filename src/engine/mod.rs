//! Scan engine: discover → load → classify, then (M1, later) prefilter,
//! extract, analyze and rules. Findings are sorted deterministically.

use std::collections::BTreeMap;
use std::path::PathBuf;

use std::panic::{self, AssertUnwindSafe};

use rayon::prelude::*;

use crate::analyze;
use crate::classify::{self, FileKind};
use crate::discover::{self, DiscoverOptions, TreeFact};
use crate::extract::{self, Extracted};
use crate::source::Source;
use crate::{Error, source};

mod prefilter;

pub use prefilter::{DEFAULT_ANCHORS, Prefilter};

/// Options for one scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Root of the tree to scan.
    pub root: PathBuf,
    pub discover: DiscoverOptions,
}

impl ScanOptions {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        ScanOptions {
            root: root.into(),
            discover: DiscoverOptions::default(),
        }
    }
}

/// Result of one scan.
#[derive(Debug, Default)]
pub struct ScanReport {
    /// Files loaded and classified as something the scanner reads.
    pub files_scanned: usize,
    /// Scanned files per kind (`FileKind::name`).
    pub by_kind: BTreeMap<&'static str, usize>,
    /// Files not scanned, by reason (coverage footer).
    pub skipped: BTreeMap<&'static str, usize>,
    /// Scanned files decoded lossily (invalid UTF-8).
    pub lossy: usize,
    /// Scanned files without any prefilter anchor (not extracted).
    pub no_anchor: usize,
    /// Execution units and regions extracted.
    pub units: usize,
    pub regions: usize,
    /// git invocations found; how many were parse-degraded (lexer fallback,
    /// parse error, approximate spans: corpus metric R3, target ≤ 2%); how
    /// many call git through a variable (`"$GIT" …`).
    pub git_calls: usize,
    pub git_calls_degraded: usize,
    pub git_calls_dynamic: usize,
    pub events: usize,
    pub tree_facts: Vec<TreeFact>,
    /// Problems that are not findings (parse fallbacks, limits, internal errors).
    pub diagnostics: Vec<FileDiag>,
    /// Findings, sorted by path, line, column, rule.
    pub findings: Vec<Finding>,
}

/// One finding. Placeholder until rules land.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub code: &'static str,
}

/// A diagnostic attached to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiag {
    pub path: String,
    pub code: &'static str,
    pub message: String,
}

/// A file ready for extraction.
#[derive(Debug)]
pub struct LoadedFile {
    pub rel: String,
    pub kind: FileKind,
    pub source: Source,
}

/// Scan a tree. Never executes git or repository code.
///
/// Per file (in parallel): load → classify → prefilter → extract. Each file
/// runs under `catch_unwind`: a panic becomes an `internal` diagnostic for
/// that file and the scan continues (T5). Results are merged in path order.
pub fn scan(options: &ScanOptions) -> Result<ScanReport, Error> {
    let found = discover::walk(&options.root, &options.discover)?;
    let mut report = ScanReport {
        tree_facts: found.tree_facts,
        ..ScanReport::default()
    };
    for (skip, n) in &found.skipped {
        *report.skipped.entry(skip.as_str()).or_default() += n;
    }
    let pre = Prefilter::default();
    let max = options.discover.max_file_bytes;
    let outcomes: Vec<Outcome> = found
        .files
        .par_iter()
        .map(|cand| {
            panic::catch_unwind(AssertUnwindSafe(|| process(cand, max, &pre)))
                .unwrap_or_else(|p| Outcome::Panicked(panic_message(&p)))
        })
        .collect();
    for (cand, out) in found.files.iter().zip(outcomes) {
        match out {
            Outcome::Skipped(reason) => *report.skipped.entry(reason).or_default() += 1,
            Outcome::Scanned(f) => {
                report.files_scanned += 1;
                *report.by_kind.entry(f.kind.name()).or_default() += 1;
                report.lossy += usize::from(f.lossy);
                match f.extracted {
                    None => report.no_anchor += 1,
                    Some((ex, stats)) => {
                        report.units += ex.units.len();
                        report.regions += ex.regions().count();
                        report.git_calls += stats.git_calls;
                        report.git_calls_degraded += stats.degraded;
                        report.git_calls_dynamic += stats.dynamic;
                        report.events += stats.events;
                        for d in ex.diags {
                            report.diagnostics.push(FileDiag {
                                path: cand.rel.clone(),
                                code: d.code,
                                message: d.message,
                            });
                        }
                    }
                }
            }
            Outcome::Panicked(msg) => report.diagnostics.push(FileDiag {
                path: cand.rel.clone(),
                code: "internal",
                message: format!("internal error, file skipped: {msg}"),
            }),
        }
    }
    report.findings.sort();
    Ok(report)
}

enum Outcome {
    Skipped(&'static str),
    Scanned(Scanned),
    Panicked(String),
}

struct Scanned {
    kind: FileKind,
    lossy: bool,
    /// `None`: no prefilter anchor, extraction skipped.
    extracted: Option<(Extracted, Stats)>,
}

#[derive(Default)]
struct Stats {
    git_calls: usize,
    degraded: usize,
    dynamic: usize,
    events: usize,
}

fn process(cand: &discover::FileCandidate, max: u64, pre: &Prefilter) -> Outcome {
    let f = match load(cand, max) {
        Ok(f) => f,
        Err(reason) => return Outcome::Skipped(reason),
    };
    let extracted = pre.hit(&f.source.text).then(|| {
        let ex = extract::extract(f.kind, &f.source);
        let mut stats = Stats::default();
        for unit in &ex.units {
            let uf = analyze::analyze_unit(unit);
            for facts in &uf.regions {
                stats.git_calls += facts.git_calls.len();
                stats.degraded += facts.git_calls.iter().filter(|g| g.degraded).count();
                stats.dynamic += facts.git_calls.iter().filter(|g| g.dynamic_exe).count();
            }
            stats.events += uf.events.len();
        }
        (ex, stats)
    });
    Outcome::Scanned(Scanned {
        kind: f.kind,
        lossy: f.source.lossy,
        extracted,
    })
}

fn panic_message(p: &Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

/// Load and classify one candidate. Files whose extension already rules them
/// out are not read at all; others are read so the shebang (and `runs:` for
/// `action.yml`) can decide.
fn load(cand: &discover::FileCandidate, max: u64) -> Result<LoadedFile, &'static str> {
    let by_path = classify::classify(&cand.rel, b"");
    let name = cand.rel.rsplit('/').next().unwrap_or(&cand.rel);
    let has_ext = name.trim_start_matches('.').contains('.');
    if by_path.is_none() && has_ext {
        return Err("unclassified");
    }
    if by_path == Some(FileKind::Docs) {
        return Err("docs");
    }
    let source = Source::load(&cand.abs, max).map_err(source::Skip::as_str)?;
    let head = &source.text.as_bytes()[..source.text.len().min(4096)];
    match classify::classify(&cand.rel, head) {
        Some(FileKind::Docs) => Err("docs"),
        Some(kind) => Ok(LoadedFile {
            rel: cand.rel.clone(),
            kind,
            source,
        }),
        None => Err("unclassified"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_kinds_and_skips() {
        let dir = tempfile::tempdir().unwrap();
        let w = |p: &str, b: &[u8]| {
            let path = dir.path().join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b).unwrap();
        };
        w(".github/workflows/ci.yml", b"on: push\n");
        w("deploy", b"#!/bin/sh\ngit init\n");
        w("notes", b"plain text, no shebang\n");
        w("logo.png", b"\x89PNG\0\0");
        w("README.md", b"# x\n");
        w("bin.sh", b"\0\0\0");
        w("bad.sh", b"echo \xff git\n");
        let r = scan(&ScanOptions::new(dir.path())).unwrap();
        assert_eq!(r.files_scanned, 3);
        assert_eq!(r.by_kind["shell"], 2);
        assert_eq!(r.by_kind["github-workflow"], 1);
        assert_eq!(r.skipped["unclassified"], 2, "logo.png unread, notes read");
        assert_eq!(r.skipped["docs"], 1);
        assert_eq!(r.skipped["binary"], 1);
        assert_eq!(r.lossy, 1);
        assert_eq!(r.no_anchor, 1, "ci.yml has no git anchor");
        assert_eq!(r.regions, 2, "deploy + bad.sh");
        assert_eq!(r.git_calls, 1, "deploy: git init");
    }

    #[test]
    fn yaml_fallback_is_a_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let wf = dir.path().join(".github/workflows");
        std::fs::create_dir_all(&wf).unwrap();
        std::fs::write(
            wf.join("a.yml"),
            "jobs:\n  x: [\n  ]\n  steps:\n    - run: git init\n",
        )
        .unwrap();
        let r = scan(&ScanOptions::new(dir.path())).unwrap();
        assert_eq!(r.diagnostics.len(), 1);
        assert_eq!(r.diagnostics[0].code, "yaml-parse");
        assert_eq!(r.diagnostics[0].path, ".github/workflows/a.yml");
        assert_eq!(r.regions, 1);
        assert_eq!(
            (r.git_calls, r.git_calls_degraded),
            (1, 1),
            "fallback is degraded"
        );
    }
}
