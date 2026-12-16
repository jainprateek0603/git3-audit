//! Scan engine: discover → load → classify, then (M1, later) prefilter,
//! extract, analyze and rules. Findings are sorted deterministically.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::classify::{self, FileKind};
use crate::discover::{self, DiscoverOptions, TreeFact};
use crate::source::Source;
use crate::{Error, source};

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
    pub tree_facts: Vec<TreeFact>,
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

/// A file ready for extraction.
#[derive(Debug)]
pub struct LoadedFile {
    pub rel: String,
    pub kind: FileKind,
    pub source: Source,
}

/// Scan a tree. Never executes git or repository code.
pub fn scan(options: &ScanOptions) -> Result<ScanReport, Error> {
    let found = discover::walk(&options.root, &options.discover)?;
    let mut report = ScanReport {
        tree_facts: found.tree_facts,
        ..ScanReport::default()
    };
    for (skip, n) in &found.skipped {
        *report.skipped.entry(skip.as_str()).or_default() += n;
    }
    let mut loaded = Vec::new();
    for cand in &found.files {
        match load(cand, options.discover.max_file_bytes) {
            Ok(file) => loaded.push(file),
            Err(reason) => *report.skipped.entry(reason).or_default() += 1,
        }
    }
    for f in &loaded {
        report.files_scanned += 1;
        *report.by_kind.entry(f.kind.name()).or_default() += 1;
        report.lossy += usize::from(f.source.lossy);
    }
    report.findings.sort();
    Ok(report)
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
        w("bad.sh", b"echo \xff\n");
        let r = scan(&ScanOptions::new(dir.path())).unwrap();
        assert_eq!(r.files_scanned, 3);
        assert_eq!(r.by_kind["shell"], 2);
        assert_eq!(r.by_kind["github-workflow"], 1);
        assert_eq!(r.skipped["unclassified"], 2, "logo.png unread, notes read");
        assert_eq!(r.skipped["docs"], 1);
        assert_eq!(r.skipped["binary"], 1);
        assert_eq!(r.lossy, 1);
    }
}
