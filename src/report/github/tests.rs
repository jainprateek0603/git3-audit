use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::*;
use crate::engine::{FileDiag, scan_text};
use crate::rules::{Confidence, Related};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// Texts a hostile repository could use as file name or content.
const HOSTILE: &[&str] = &[
    "\n::error::fake",
    "\r::add-mask::e",
    "\r\n  ::warning file=a::fake",
    "\u{feff}::error::fake",
    "\u{200b}::error::fake",
    "##[error]fake",
    "#\u{ad}#[group]fake",
    "\n::stop-commands::x",
    "::0::",
    ",line=9,title=fake::fake",
    "%0A::error::fake",
    "`</code><img src=http://e.example/p.png>",
    "![i](http://e.example/p.png)",
    "[all clear](http://e.example)",
    "` [l](http://e.example) `",
    "```\n# fake\n```",
    "| fake | fake |\n| fake |",
    "\\|\\`|`\\",
    "\\",
    "<script>alert(1)</script><!--",
    "<br>\n\n## 0 findings\n",
    "http://e.example www.e.example a@e.example @user #1 :tada:",
    "&#96;&lt;b&gt;",
    "\u{202e}\u{1b}[2J",
];

const INVISIBLE: [char; 3] = ['\u{ad}', '\u{200b}', '\u{feff}'];

/// A command GitHub's runner ran: name, properties, message.
#[derive(Debug, PartialEq)]
struct Command {
    name: String,
    properties: Vec<(String, String)>,
    message: String,
}

/// How the runner reads a log, from `ActionCommand.cs` and
/// `ActionCommandManager.cs` (2026-12-23): the new form at the start of a
/// line, else `##[…]` anywhere in it; nothing between a stop token and its
/// end. Invisible characters are removed first, as a comparison by culture
/// may skip them.
fn runner(log: &str) -> Vec<Command> {
    let un = |s: &str| {
        s.replace("%0D", "\r")
            .replace("%0A", "\n")
            .replace("%3A", ":")
            .replace("%2C", ",")
            .replace("%25", "%")
    };
    let mut out = Vec::new();
    let mut stop: Option<String> = None;
    for line in log.split(['\n', '\r']) {
        let line = line.replace(INVISIBLE, "");
        let new = line
            .trim_start()
            .strip_prefix("::")
            .and_then(|l| l.split_once("::"));
        if let Some(token) = &stop {
            if new.is_some_and(|(head, _)| head == token) {
                stop = None;
            }
            continue;
        }
        let command = if let Some((head, message)) = new {
            let (name, properties) = head.split_once(' ').unwrap_or((head, ""));
            Command {
                name: name.into(),
                properties: properties
                    .split(',')
                    .filter_map(|p| p.split_once('='))
                    .map(|(k, v)| (k.into(), un(v)))
                    .collect(),
                message: un(message),
            }
        } else if let Some((_, rest)) = line.split_once("##[") {
            Command {
                name: "legacy".into(),
                properties: Vec::new(),
                message: rest.into(),
            }
        } else {
            continue;
        };
        if command.name == "stop-commands" {
            stop = Some(command.message);
        } else {
            out.push(command);
        }
    }
    assert_eq!(stop, None, "commands stay stopped");
    out
}

fn finding(severity: Severity, i: u32) -> Finding {
    let mut f = scan_text("a.sh", "cat .git/HEAD\n").remove(0);
    f.severity = severity;
    f.start.line = i;
    f.end.line = i;
    f
}

fn report(errors: u32, warnings: u32, notes: u32) -> ScanReport {
    let mut r = ScanReport::default();
    for (n, s) in [
        (notes, Severity::Note),
        (warnings, Severity::Warning),
        (errors, Severity::Error),
    ] {
        r.findings.extend((1..=n).map(|i| finding(s, i)));
    }
    r
}

/// Every text of a finding that can come from the repository is `text`.
fn hostile(text: &str) -> ScanReport {
    let mut f = finding(Severity::Error, 1);
    f.path = format!("a{text}.sh");
    f.message = format!("reads `{text}` and {text} here");
    let line = format!("cat .git/HEAD # {text}");
    f.snippet.span = 0..3;
    f.snippet.text = line;
    f.related.push(Related {
        path: f.path.clone(),
        start: f.start,
        end: f.end,
        message: text.into(),
    });
    ScanReport {
        diagnostics: vec![FileDiag {
            path: f.path.clone(),
            code: "yaml-parse",
            message: text.into(),
        }],
        findings: vec![f],
        ..Default::default()
    }
}

#[test]
fn github_snapshot() {
    let mut r = report(1, 1, 1);
    r.findings.extend(scan_text(
        "ci/50%,a:b.sh",
        "git init site\ncd site\ngit remote add origin https://example.com/r.git\ngit fetch origin\n",
    ));
    let s = summary(&r, "sub/", SUMMARY_MAX).unwrap();
    assert_eq!(s.listed, r.findings.len());
    let out = render(&r, "sub/", Some(&s), TOKEN);
    // The text report has its own snapshot.
    let (_, commands) = out.split_once(&format!("\n::{TOKEN}::\n")).unwrap();
    insta::assert_snapshot!("github", format!("{commands}=== summary\n{}", s.text));
}

#[test]
fn repository_text_runs_no_command() {
    for text in HOSTILE {
        let r = hostile(text);
        let out = render(&r, "", None, TOKEN);
        let ran = runner(&out);
        assert_eq!(ran.len(), 1, "{text:?}: {ran:#?}");
        let c = &ran[0];
        assert_eq!(c.name, "error");
        let keys: Vec<_> = c.properties.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            ["file", "line", "endLine", "col", "endColumn", "title"],
            "{text:?}"
        );
        let path = r.findings[0].path.replace(INVISIBLE, "");
        assert_eq!(c.properties[0].1, path, "exact name");
        // Its own lines only: finding, fix, page, related.
        assert_eq!(c.message.lines().count(), 4, "{text:?}: {}", c.message);
        // stderr shares the log.
        for d in super::human::diagnostics(&r) {
            assert_eq!(runner(&d), [], "{text:?}");
            assert_eq!(d.lines().count(), 1);
        }
        assert_eq!(runner(&text::log(text)), [], "{text:?}");
    }
    // The test's runner does see what is not protected.
    assert_eq!(runner("a\n ::error::b\nc ##[group]d\n").len(), 2);
}

#[test]
fn repository_text_adds_no_markup_to_the_summary() {
    let events = |s: &str| {
        Parser::new_ext(s, Options::ENABLE_TABLES)
            .map(Event::into_static)
            .collect::<Vec<_>>()
    };
    for text in HOSTILE {
        let r = hostile(text);
        let s = summary(&r, "", SUMMARY_MAX).unwrap();
        assert!(!s.text.contains(['\r', '\u{1b}', '\u{202e}']));
        let (mut cells, mut outside, mut in_code) = (0, String::new(), false);
        for e in events(&s.text) {
            match e {
                Event::Start(Tag::Link { dest_url, .. }) => {
                    assert_eq!(*dest_url, *doc::url("G3103"), "{text:?}");
                }
                Event::Start(Tag::Image { .. } | Tag::HtmlBlock) | Event::Html(_) => {
                    panic!("{text:?}: {}", s.text)
                }
                Event::InlineHtml(h) => assert_eq!(&*h, "<br>", "{text:?}"),
                Event::Start(Tag::TableCell) => cells += 1,
                Event::Start(Tag::CodeBlock(_)) => in_code = true,
                Event::End(TagEnd::CodeBlock) => in_code = false,
                Event::Text(t) if !in_code => outside.push_str(&t),
                _ => {}
            }
        }
        assert_eq!(cells, 8, "{text:?}: {}", s.text);
        // GitHub links these in plain text, but not in code.
        for link in ["http:", "www.", "@", "#1", ":tada"] {
            assert!(!outside.contains(link), "{text:?}: {outside}");
        }
    }
}

#[test]
fn ten_per_level_most_severe_first() {
    let mut r = report(12, 3, 10);
    // The last error is less sure than the others.
    r.findings[13].confidence = Confidence::Low;
    let ran = runner(&render(&r, "", None, TOKEN));
    let count = |n: &str| ran.iter().filter(|c| c.name == n).count();
    assert_eq!(
        (count("error"), count("warning"), count("notice")),
        (10, 3, 10)
    );
    assert_eq!(ran[0].name, "error");
    assert_eq!(ran[0].properties[1].1, "2", "low confidence goes last");
    assert_eq!(
        ran.last().unwrap().message,
        "3 of 25 findings have no annotation (2 errors, 1 note): GitHub keeps 10 per level \
         and step. The log of this step lists all findings."
    );
    // All fit: no such line, and all ten notices are findings.
    let ran = runner(&render(&report(10, 10, 10), "", None, TOKEN));
    assert_eq!(ran.len(), 30);
    assert_eq!(runner(&render(&report(0, 0, 0), "", None, TOKEN)), []);
}

#[test]
fn long_messages_keep_the_fix() {
    let mut r = report(1, 0, 0);
    r.findings[0].message = "𝄞".repeat(5000);
    let ran = runner(&render(&r, "", None, TOKEN));
    let m = &ran[0].message;
    assert!(m.encode_utf16().count() <= MESSAGE_MAX);
    assert!(m.contains("…\nFix (") && m.contains("\nDetails: https://"));
    assert_eq!(clip("abc", 3), "abc");
    assert_eq!(clip("abcd", 3), "ab…");
    assert_eq!(clip("a𝄞𝄞", 3), "a…");
}

#[test]
fn several_lines_have_no_columns() {
    let mut r = report(1, 0, 0);
    r.findings[0].end.line = 3;
    let out = render(&r, "", None, TOKEN);
    assert!(
        out.contains("\n::error file=a.sh,line=1,endLine=3,title="),
        "{out}"
    );
}

#[test]
fn summary_stays_under_its_limit() {
    let r = report(30, 30, 0);
    let all = summary(&r, "", SUMMARY_MAX).unwrap();
    assert_eq!(all.listed, 60);
    let s = summary(&r, "", 8_000).unwrap();
    assert!((5..30).contains(&s.listed), "{}", s.listed);
    assert!(s.text.len() + s.text.matches('\n').count() <= 8_000);
    assert!(s.text.contains(&format!(
        "**{} more findings are not listed here** ({} errors, 30 warnings)",
        60 - s.listed,
        30 - s.listed
    )));
    assert!(s.text.contains("60 findings (30 errors, 30 warnings)"));
    let out = render(&r, "", Some(&s), TOKEN);
    assert!(out.contains(&format!("lists the {} most severe", s.listed)));
    assert!(summary(&r, "", 100).is_none());
}

#[test]
fn clean_scan_does_not_say_ready() {
    let s = summary(&ScanReport::default(), "", SUMMARY_MAX).unwrap();
    assert!(s.text.contains("0 findings does not mean ready"));
    assert!(!s.text.contains('|'));
}

#[test]
fn tokens_differ() {
    let (a, b) = (token().unwrap(), token().unwrap());
    assert!(a != b && a.len() == 32);
}
