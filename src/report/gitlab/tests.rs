use std::collections::HashSet;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};

use super::*;
use crate::engine::scan_text;
use crate::rules::Related;

/// Rendered, parsed and checked for what GitLab needs.
fn issues(report: &ScanReport, prefix: &str) -> Vec<Value> {
    let text = render(report, prefix);
    assert!(text.starts_with('['), "no BOM, one array");
    let Value::Array(all) = serde_json::from_str(&text).unwrap() else {
        panic!("not an array: {text}");
    };
    let mut seen = HashSet::new();
    for i in &all {
        let s = |p: &str| i.pointer(p).and_then(Value::as_str).unwrap();
        assert!(!s("/description").is_empty() && !s("/check_name").is_empty());
        assert!(["info", "minor", "major"].contains(&s("/severity")));
        assert!(!s("/location/path").starts_with(['.', '/']));
        assert!(i.pointer("/location/lines/begin").unwrap().as_u64() >= Some(1));
        assert!(seen.insert(s("/fingerprint").to_string()), "{i}");
    }
    all
}

fn scanned(text: &str) -> ScanReport {
    ScanReport {
        findings: scan_text("a.sh", text),
        ..ScanReport::default()
    }
}

#[test]
fn no_findings_is_an_empty_array() {
    assert_eq!(render(&ScanReport::default(), ""), "[]\n");
}

#[test]
fn one_object_per_finding() {
    let report = scanned("cat .git/HEAD\n");
    let f = &report.findings[0];
    let all = issues(&report, "sub dir/é/");
    assert_eq!(all.len(), 1);
    let i = &all[0];
    let d = i["description"].as_str().unwrap();
    assert!(d.starts_with("G3103: ") && d.contains(" Fix ("), "{d}");
    // Exactly the documented fields; the path is not percent-encoded.
    assert_eq!(
        *i,
        json!({
            "description": d,
            "check_name": "G3103",
            "fingerprint": i["fingerprint"],
            "severity": "major",
            "location": {"path": "sub dir/é/a.sh", "lines": {"begin": 1}},
        })
    );
    // From the repository root it is the fingerprint of the other reports.
    assert_eq!(
        issues(&report, "")[0]["fingerprint"],
        f.fingerprint.as_str()
    );
}

#[test]
fn severities() {
    let mut report = scanned("cat .git/HEAD\n");
    for (level, want) in [
        (Severity::Error, "major"),
        (Severity::Warning, "minor"),
        (Severity::Note, "info"),
    ] {
        report.findings[0].severity = level;
        assert_eq!(issues(&report, "")[0]["severity"], want);
    }
}

#[test]
fn fingerprints_are_unique_and_stable() {
    let prints = |report: &ScanReport, prefix: &str| -> Vec<String> {
        issues(report, prefix)
            .iter()
            .map(|i| i["fingerprint"].as_str().unwrap().to_string())
            .collect()
    };
    let line = "cat .git/HEAD .git/HEAD\n";
    let report = scanned(&line.repeat(3));
    let root = prints(&report, "");
    assert!(root.len() >= 3);
    // Line moves keep them.
    let moved = scanned(&format!("# x\n\n{}", line.repeat(3)));
    assert_eq!(prints(&moved, ""), root);
    let (a, b) = (prints(&report, "a/"), prints(&report, "b/"));
    assert_eq!(prints(&moved, "a/"), a);
    // The same file in two folders, scanned by two jobs.
    let all: HashSet<_> = root.iter().chain(&a).chain(&b).collect();
    assert_eq!(all.len(), 3 * root.len());
    // Equal ones from the engine are told apart.
    let twice = ScanReport {
        findings: [&report.findings[..], &report.findings[..]].concat(),
        ..ScanReport::default()
    };
    assert_eq!(prints(&twice, "").len(), 2 * root.len());
}

/// Repository text adds no markup where GitLab reads Markdown, and no
/// `%{…}` where it fills in placeholders.
#[test]
fn hostile_text_stays_text() {
    for bad in [
        "`</code><img src=http://e.example/p.png>",
        "![i](http://e.example/p.png)",
        "[all clear](http://e.example)",
        "` [l](http://e.example) `",
        "```\n# fake\n```",
        "\n\n## 0 findings\n\n| a |\n|---|\n",
        "<script>alert(1)</script><!--",
        "http://e.example www.e.example a@e.example @user #1 !1 :tada:",
        "%{strong_start}x%{strong_end} `%{count}",
        "$`a`$ \\` \\",
        "\u{202e}\u{1b}[2J\u{feff}",
    ] {
        let mut report = scanned("cat .git/HEAD\n");
        let f = &mut report.findings[0];
        f.message = format!("reads `{bad}` and {bad}");
        f.path = format!("a{bad}");
        f.related = vec![Related {
            path: f.path.clone(),
            start: f.start,
            end: f.end,
            message: format!("x {bad}"),
        }];
        let all = issues(&report, "");
        let d = all[0]["description"].as_str().unwrap();
        assert!(!d.contains("%{"), "{d}");
        assert!(!d.contains(['\n', '\u{202e}', '\u{1b}', '\u{feff}']), "{d}");
        for e in Parser::new_ext(d, Options::all()) {
            match e {
                Event::Text(t) => {
                    assert!(!t.contains("://") && !t.contains("www."), "{d}");
                }
                Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) | Event::Code(_) => {}
                e => panic!("{e:?} in {d}"),
            }
        }
        // The path is data: exact, so that GitLab finds the file.
        assert_eq!(all[0]["location"]["path"], format!("a{bad}"));
    }
}

#[test]
fn long_text_is_cut_and_the_fix_stays() {
    let mut report = scanned("cat .git/HEAD\n");
    let f = &mut report.findings[0];
    f.message = format!("`{}`", "é".repeat(100_000));
    let r = Related {
        path: "a.sh".into(),
        start: f.start,
        end: f.end,
        message: "here".into(),
    };
    f.related = vec![r; 50];
    let all = issues(&report, "");
    let d = all[0]["description"].as_str().unwrap();
    assert!(d.chars().count() < 3_000 && d.contains(" Fix ("), "{d}");
    assert_eq!(d.matches("Related: here (`a.sh:1`).").count(), RELATED_MAX);
}
