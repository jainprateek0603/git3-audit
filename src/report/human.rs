//! Human-readable report (rustc-style snippets later).

use crate::ScanReport;

/// Print the report to stdout.
pub fn print(report: &ScanReport) {
    let n = report.findings.len();
    let noun = if n == 1 { "finding" } else { "findings" };
    println!("{n} {noun}");
}
