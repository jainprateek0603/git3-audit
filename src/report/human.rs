//! Human-readable report (rustc-style snippets later).

use crate::ScanReport;

/// Print the report to stdout.
pub fn print(report: &ScanReport) {
    print!("{}", render(report));
    for d in &report.diagnostics {
        eprintln!("note[{}]: {}: {}", d.code, d.path, d.message);
    }
}

/// Findings count, then a coverage footer so a clean result is never silent
/// about what was not read.
pub fn render(report: &ScanReport) -> String {
    let n = report.findings.len();
    let noun = if n == 1 { "finding" } else { "findings" };
    let mut out = format!("{n} {noun}\n");
    if report.files_scanned == 0 && report.skipped.is_empty() {
        return out;
    }
    let kinds = join(report.by_kind.iter().map(|(k, n)| format!("{k} {n}")));
    let files = if report.files_scanned == 1 {
        "file"
    } else {
        "files"
    };
    out.push_str(&format!("scanned {} {files}", report.files_scanned));
    if !kinds.is_empty() {
        out.push_str(&format!(" ({kinds})"));
    }
    out.push('\n');
    if report.git_calls > 0 {
        out.push_str(&format!(
            "git calls: {} ({} parse-degraded, {} via a variable)\n",
            report.git_calls, report.git_calls_degraded, report.git_calls_dynamic
        ));
    }
    if report.no_anchor > 0 {
        out.push_str(&format!("no git reference: {}\n", report.no_anchor));
    }
    if !report.skipped.is_empty() {
        let skipped = join(report.skipped.iter().map(|(k, n)| format!("{k} {n}")));
        out.push_str(&format!("not scanned: {skipped}\n"));
    }
    if report.lossy > 0 {
        out.push_str(&format!(
            "{} file(s) not valid UTF-8: columns may be approximate\n",
            report.lossy
        ));
    }
    out
}

fn join(it: impl Iterator<Item = String>) -> String {
    it.collect::<Vec<_>>().join(", ")
}
