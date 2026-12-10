//! Scan engine: anchor prefilter (Aho-Corasick), parallel per-file pipeline with
//! `catch_unwind`, and deterministic sorting of findings.

use std::path::PathBuf;

use crate::{Error, discover};

/// Options for one scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Root of the tree to scan.
    pub root: PathBuf,
}

/// Result of one scan.
#[derive(Debug, Default)]
pub struct ScanReport {
    /// Number of files considered.
    pub files_scanned: usize,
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

/// Scan a tree. Never executes git or repository code.
pub fn scan(options: &ScanOptions) -> Result<ScanReport, Error> {
    let files = discover::walk(&options.root)?;
    let mut report = ScanReport {
        files_scanned: files.len(),
        findings: Vec::new(),
    };
    report.findings.sort();
    Ok(report)
}
