use std::sync::LazyLock;

use serde_json::{Value, json};

use super::*;
use crate::config::Config;
use crate::engine::scan_example;
use crate::rules::{DefaultState, RULES};
use crate::{ScanOptions, scan};

const OFFICIAL: &str = include_str!("../../../tests/sarif/sarif-schema-2.1.0.json");

/// Files covering each kind of result: related location, non-ASCII columns,
/// two suppressions, a YAML parse note, a path that needs encoding.
const FILES: &[(&str, &str)] = &[
    (
        ".github/workflows/bad.yml",
        "jobs:\n  x: [\n  ]\n  steps:\n    - run: cat .git/HEAD\n",
    ),
    (
        "a b/50%#1.sh",
        "#!/bin/sh\necho 'é𝄞'; git whatchanged # é\n",
    ),
    (
        "deploy.sh",
        "git init site\ncd site\ngit remote add origin https://example.com/r.git\ngit fetch origin\n",
    ),
    ("legacy/old.sh", "cat .git/HEAD\n"),
    (
        "ok.sh",
        "cat .git/HEAD # git3-audit: ignore[G3103] prints the raw file\n",
    ),
];
const TOML: &str = "[rules]\nG3501 = \"off\"\nG3407 = { severity = \"note\" }\n\
                    [[ignore]]\npaths = [\"legacy/\"]\nreason = \"removed in Q2\"\n";

fn scanned(files: &[(&str, &str)], toml: &str) -> (ScanReport, Policy) {
    let dir = tempfile::tempdir().unwrap();
    for (p, t) in files {
        let path = dir.path().join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, t).unwrap();
    }
    let cfg = Config::parse(toml, "t.toml").unwrap();
    let (policy, w) = Policy::from_config(&cfg, "t.toml", RULES).unwrap();
    assert!(w.is_empty(), "{w:?}");
    let mut o = ScanOptions::new(dir.path());
    o.policy = policy.clone();
    (scan(&o).unwrap(), policy)
}

fn sarif(files: &[(&str, &str)], toml: &str, options: &Options, limits: Limits) -> Value {
    let (report, policy) = scanned(files, toml);
    let out = render_within(&report, &policy, RULES, options, limits);
    let v = serde_json::from_str(&out.text).unwrap();
    check(&v).unwrap();
    v
}

fn all() -> Options {
    Options {
        category: Some("git3".into()),
        suppressed: true,
        prefix: "sub dir/".into(),
    }
}

/// Valid by the official schema and complete for GitHub.
fn check(v: &Value) -> Result<(), String> {
    static SCHEMA: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(OFFICIAL).unwrap());
    schema::validate(&SCHEMA, &SCHEMA, v, "$")?;
    let run = &v["runs"][0];
    for r in run["tool"]["driver"]["rules"].as_array().unwrap() {
        let len = |p: &str| r.pointer(p).unwrap().as_str().unwrap().chars().count();
        assert!((1..=255).contains(&len("/name")));
        assert!((1..=1024).contains(&len("/shortDescription/text")));
        assert!((1..=1024).contains(&len("/fullDescription/text")));
        assert!(len("/help/text") > 0 && len("/help/markdown") > 0);
        assert!(r["properties"]["tags"].as_array().unwrap().len() <= 10);
        assert!(r["properties"].get("security-severity").is_none());
    }
    for r in run["results"].as_array().unwrap() {
        assert!(!r["message"]["text"].as_str().unwrap().is_empty());
        let i = r["ruleIndex"].as_u64().unwrap() as usize;
        assert_eq!(run["tool"]["driver"]["rules"][i]["id"], r["ruleId"]);
        let related = r["relatedLocations"].as_array();
        for l in r["locations"]
            .as_array()
            .unwrap()
            .iter()
            .chain(related.into_iter().flatten())
        {
            let g = &l["physicalLocation"]["region"];
            let n = |k: &str| g[k].as_u64().unwrap();
            assert!((n("startLine"), n("startColumn")) <= (n("endLine"), n("endColumn")));
        }
        for l in related.into_iter().flatten() {
            let link = format!("]({})", l["id"]);
            assert!(r["message"]["text"].as_str().unwrap().contains(&link));
        }
    }
    Ok(())
}

fn by_rule<'a>(v: &'a Value, code: &str) -> Vec<&'a Value> {
    v["runs"][0]["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["ruleId"] == code)
        .collect()
}

#[test]
fn official_schema_accepts_the_report() {
    let mut v = sarif(FILES, TOML, &all(), GITHUB);
    // Nothing found at all is valid too, and keeps `results`.
    let empty = sarif(&[], "", &Options::default(), GITHUB);
    assert_eq!(empty["runs"][0]["results"], json!([]));
    assert!(empty["runs"][0].get("automationDetails").is_none());

    // The validator rejects what the schema forbids.
    for (at, bad) in [
        ("/version", json!("2.0.0")),
        ("/runs/0/columnKind", json!("bytes")),
        ("/runs/0/results/0/level", json!("fatal")),
        ("/runs/0/results/0/ruleIndex", json!(-2)),
        ("/runs/0/results/0/locations/0/physicalLocation", json!({})),
        (
            "/runs/0/results/0/locations/0/physicalLocation/artifactLocation/uri",
            json!("a b.sh"),
        ),
        (
            "/runs/0/results/0/locations/0/physicalLocation/region/startLine",
            json!(0),
        ),
        ("/runs/0/tool/driver/rules/0/helpUri", json!("rules.md")),
        ("/runs/0/results/0/message", json!({"txt": "x"})),
        ("/runs/0/invocations/0/executionSuccessful", json!("yes")),
        ("/runs/0/automationDetails/guid", json!("1")),
    ] {
        if let Some((parent, key)) = at.rsplit_once('/')
            && let Some(Value::Object(map)) = v.pointer_mut(parent)
        {
            let old = map.insert(key.into(), bad);
            assert!(check(&v).is_err(), "{at}");
            let map = v.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            match old {
                Some(o) => map.insert(key.into(), o),
                None => map.remove(key),
            };
        } else {
            panic!("{at}");
        }
    }
    check(&v).unwrap();
}

#[test]
fn locations_are_code_points_and_encoded() {
    let v = sarif(FILES, TOML, &all(), GITHUB);
    let r = by_rule(&v, "G3401")[0];
    let loc = &r["locations"][0]["physicalLocation"];
    assert_eq!(
        loc["artifactLocation"]["uri"],
        "sub%20dir/a%20b/50%25%231.sh"
    );
    assert_eq!(loc["artifactLocation"]["uriBaseId"], ROOT);
    // `é` and the clef are one column each.
    assert_eq!(
        loc["region"],
        json!({"startLine": 2, "startColumn": 12, "endLine": 2, "endColumn": 27})
    );
    let r = by_rule(&v, "G3701")[0];
    let related = &r["relatedLocations"][0];
    assert_eq!(related["id"], 1);
    assert_eq!(
        related["physicalLocation"]["region"],
        json!({"startLine": 1, "startColumn": 1, "endLine": 1, "endColumn": 14})
    );
    let note = &v["runs"][0]["invocations"][0]["toolExecutionNotifications"][0];
    assert_eq!(note["descriptor"]["id"], "yaml-parse");
    assert_eq!(
        note["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "sub%20dir/.github/workflows/bad.yml"
    );
}

#[test]
fn encodes_paths() {
    assert_eq!(encode("a/b-c_d.~e/@x+y(1).sh"), "a/b-c_d.~e/@x+y(1).sh");
    assert_eq!(encode("c:x?.sh"), "c%3Ax%3F.sh");
    assert_eq!(encode("é\\[a]\n"), "%C3%A9%5C%5Ba%5D%0A");
}

#[test]
fn suppressed_only_on_request() {
    let v = sarif(FILES, TOML, &Options::default(), GITHUB);
    let left = by_rule(&v, "G3103");
    assert_eq!(left.len(), 1, "bad.yml");
    assert!(left[0].get("suppressions").is_none());
    assert_eq!(v["runs"][0]["properties"]["suppressedConfig"], 1);
    assert_eq!(v["runs"][0]["properties"]["suppressedInline"], 1);
    let v = sarif(FILES, TOML, &all(), GITHUB);
    let s: Vec<_> = by_rule(&v, "G3103")
        .iter()
        .filter_map(|r| r.get("suppressions").cloned())
        .collect();
    assert_eq!(
        s,
        [
            json!([{"kind": "external", "justification": "removed in Q2"}]),
            json!([{"kind": "inSource", "justification": "prints the raw file"}]),
        ]
    );
    assert!(by_rule(&v, "G3401")[0].get("suppressions").is_none());
}

#[test]
fn rules_follow_the_policy() {
    let v = sarif(FILES, TOML, &all(), GITHUB);
    let rules = v["runs"][0]["tool"]["driver"]["rules"].as_array().unwrap();
    let off = |r: &&&dyn crate::rules::Rule| r.meta().default == DefaultState::Off;
    assert_eq!(
        rules.len(),
        RULES.len() - 1 - RULES.iter().filter(off).count()
    );
    assert!(rules.iter().all(|r| r["id"] != "G3501"));
    let r = rules.iter().find(|r| r["id"] == "G3407").unwrap();
    assert_eq!(r["defaultConfiguration"]["level"], "note");
    assert_eq!(r["properties"]["problem.severity"], "recommendation");
    assert_eq!(v["runs"][0]["automationDetails"]["id"], "git3/");
}

/// All examples go into one report: a tree on disk and a rule list per
/// example would take most of the test time and check the same thing again.
#[test]
fn every_rule_example_is_valid() {
    let mut report = ScanReport::default();
    for r in RULES {
        for e in r.meta().examples.iter().filter(|e| e.fires) {
            let found = scan_example(e);
            assert!(found.iter().any(|f| f.code == r.meta().code), "{}", e.text);
            report.findings.extend(found);
        }
    }
    let out = render(&report, &Policy::all_on(), RULES, &Options::default());
    let v = serde_json::from_str(&out.text).unwrap();
    check(&v).unwrap();
    for r in RULES {
        assert!(!by_rule(&v, r.meta().code).is_empty());
    }
    let results = v["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), report.findings.len());
}

/// Errors, then warnings by confidence: the least important go first.
#[test]
fn result_limit_drops_the_least_severe() {
    let files = [
        ("a.sh", "git config core.preferSymlinkRefs true\n"),
        ("b.sh", "cat .git/HEAD\ncat .git/HEAD\n"),
        ("c.sh", "git config core.preferSymlinkRefs true\n"),
        (
            "d.sh",
            "cat .git/HEAD # git3-audit: ignore[G3103] suppressed\n",
        ),
    ];
    let limits = Limits {
        results: 3,
        ..GITHUB
    };
    let v = sarif(&files, "", &all(), limits);
    let run = &v["runs"][0];
    let left: Vec<_> = run["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let uri = &r["locations"][0]["physicalLocation"]["artifactLocation"]["uri"];
            uri.as_str().unwrap().rsplit('/').next().unwrap()
        })
        .collect();
    assert_eq!(left, ["a.sh", "b.sh", "b.sh"], "still in report order");
    assert_eq!(run["properties"]["droppedResults"], 2);
    let note = &run["invocations"][0]["toolExecutionNotifications"][0];
    assert_eq!(note["level"], "warning");
    assert_eq!(
        note["message"]["text"],
        "2 of 5 results are not in this SARIF file (1 warning, 1 suppressed): \
         GitHub code scanning accepts at most 3 results per run, so the least \
         severe were dropped; the human and JSON reports list all findings"
    );
}

#[test]
fn size_limit_drops_until_it_fits() {
    let line = "cat .git/HEAD\n";
    let text = line.repeat(400);
    let (report, policy) = scanned(&[("a.sh", &text)], "");
    let o = Options::default();
    let full = render(&report, &policy, RULES, &o);
    assert!(full.warnings.is_empty());
    let limits = Limits {
        gzip_bytes: gzip_len(full.text.as_bytes()) * 3 / 4,
        ..GITHUB
    };
    let out = render_within(&report, &policy, RULES, &o, limits);
    assert!(gzip_len(out.text.as_bytes()) <= limits.gzip_bytes);
    let v: Value = serde_json::from_str(&out.text).unwrap();
    check(&v).unwrap();
    let left = v["runs"][0]["results"].as_array().unwrap().len();
    assert!((50..400).contains(&left), "{left}");
    assert!(out.warnings[0].contains("10 MB per gzip-compressed file"));
    // Even an impossible limit ends, with no results.
    let limits = Limits {
        gzip_bytes: 1,
        ..GITHUB
    };
    let v: Value =
        serde_json::from_str(&render_within(&report, &policy, RULES, &o, limits).text).unwrap();
    assert_eq!(v["runs"][0]["properties"]["droppedResults"], 400);
}

/// The real limits, with more results than GitHub accepts. Short messages:
/// the file is over 9 MB anyway, and its size is the time this test takes.
#[test]
fn github_limits() {
    let text = "cat .git/HEAD\n".repeat(100);
    let (mut report, policy) = scanned(&[("a.sh", &text)], "");
    let mut some = std::mem::take(&mut report.findings);
    for f in &mut some {
        f.message = "short".into();
        f.fix = None;
        f.also.clear();
    }
    for i in 0..251 {
        for f in &some {
            let mut f = f.clone();
            f.path = format!("{i:03}.sh");
            f.fingerprint = format!("{:032x}", i * 1000 + f.start.line);
            report.findings.push(f);
        }
    }
    let out = render(&report, &policy, RULES, &Options::default());
    let v: Value = serde_json::from_str(&out.text).unwrap();
    let run = &v["runs"][0];
    assert_eq!(run["results"].as_array().unwrap().len(), 25_000);
    assert_eq!(run["properties"]["droppedResults"], 100);
    assert!(out.text.len() > GITHUB.gzip_bytes, "the size check ran");
    assert!(gzip_len(out.text.as_bytes()) <= 10_000_000);
    assert_eq!(out.warnings.len(), 2, "{:?}", out.warnings);
    assert!(out.warnings[1].contains("shows only the 5000 most severe"));
}

#[test]
fn repository_text_is_not_a_link() {
    assert_eq!(escape_links("a [x](http://e) b"), "a \\[x\\](http://e) b");
    assert_eq!(escape_links("grep '[0-9]'"), "grep '[0-9]'");
}

#[test]
fn truncates_at_a_word() {
    assert_eq!(truncate("abc def", 7), "abc def");
    assert_eq!(truncate("abc def gh", 8), "abc…");
    assert_eq!(truncate("ééééé", 3), "éé…");
}

#[test]
fn sarif_snapshot() {
    let mut v = sarif(FILES, TOML, &all(), GITHUB);
    let driver = &mut v["runs"][0]["tool"]["driver"];
    driver["semanticVersion"] = "[version]".into();
    // One rule is enough: the texts have their own snapshots.
    let rules = driver["rules"].as_array_mut().unwrap();
    rules.truncate(1);
    rules[0]["help"]["markdown"] = "[page]".into();
    insta::assert_snapshot!("sarif", serde_json::to_string_pretty(&v).unwrap());
}

/// JSON Schema draft 4, the part the official SARIF schema uses. An unknown
/// keyword or format panics, so nothing is skipped in silence.
mod schema {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::{LazyLock, Value};

    static URI: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^([A-Za-z0-9._~!$&'()*+,;=:@/?#\[\]-]|%[0-9A-Fa-f]{2})*$").unwrap()
    });

    /// Patterns by text. Compiling one costs far more than matching it, and
    /// the same few are checked for every result.
    static PATTERNS: LazyLock<Mutex<HashMap<String, Arc<regex::Regex>>>> =
        LazyLock::new(Mutex::default);

    fn pattern(p: &str) -> Arc<regex::Regex> {
        let mut all = PATTERNS.lock().unwrap();
        if let Some(r) = all.get(p) {
            return r.clone();
        }
        let r = Arc::new(regex::Regex::new(p).unwrap());
        all.insert(p.to_string(), r.clone());
        r
    }

    const NOTES: &[&str] = &[
        "description",
        "default",
        "$schema",
        "title",
        "id",
        "definitions",
    ];

    pub fn validate(root: &Value, schema: &Value, v: &Value, at: &str) -> Result<(), String> {
        let schema = schema.as_object().expect("schema is an object");
        if let Some(r) = schema.get("$ref") {
            let name = r.as_str().unwrap().strip_prefix("#/definitions/").unwrap();
            return validate(root, &root["definitions"][name], v, at);
        }
        for (k, s) in schema {
            keyword(root, schema, k, s, v, at)?;
        }
        Ok(())
    }

    fn keyword(
        root: &Value,
        schema: &serde_json::Map<String, Value>,
        k: &str,
        s: &Value,
        v: &Value,
        at: &str,
    ) -> Result<(), String> {
        let fail = |what: String| Err(format!("{at}: {what}"));
        match k {
            "type" => {
                let actual = match v {
                    Value::Null => "null",
                    Value::Bool(_) => "boolean",
                    Value::Number(n) if n.is_u64() || n.is_i64() => "integer",
                    Value::Number(_) => "number",
                    Value::String(_) => "string",
                    Value::Array(_) => "array",
                    Value::Object(_) => "object",
                };
                let ok = |t: &Value| t == actual || (t == "number" && actual == "integer");
                if !s.as_array().map_or_else(|| ok(s), |a| a.iter().any(ok)) {
                    return fail(format!("{actual} is not {s}"));
                }
            }
            "enum" => {
                if !s.as_array().unwrap().contains(v) {
                    return fail(format!("{v} not in enum"));
                }
            }
            "minimum" | "maximum" => {
                if let Some(n) = v.as_f64() {
                    let limit = s.as_f64().unwrap();
                    if (k == "minimum" && n < limit) || (k == "maximum" && n > limit) {
                        return fail(format!("{n}: {k} is {limit}"));
                    }
                }
            }
            "pattern" => {
                if let Some(t) = v.as_str()
                    && !pattern(s.as_str().unwrap()).is_match(t)
                {
                    return fail(format!("{t:?} does not match {s}"));
                }
            }
            "format" => {
                if let Some(t) = v.as_str() {
                    let rest = match s.as_str().unwrap() {
                        "uri" => match t.split_once(':') {
                            Some((scheme, rest)) if !scheme.contains('/') => rest,
                            _ => return fail(format!("{t:?} is not an absolute URI")),
                        },
                        "uri-reference" => t,
                        other => panic!("format {other} is not checked"),
                    };
                    if !URI.is_match(rest) {
                        return fail(format!("{t:?} is not a {s}"));
                    }
                }
            }
            "required" => {
                if let Some(map) = v.as_object() {
                    for name in s.as_array().unwrap() {
                        if !map.contains_key(name.as_str().unwrap()) {
                            return fail(format!("missing {name}"));
                        }
                    }
                }
            }
            "properties" => {
                if let Some(map) = v.as_object() {
                    for (name, s) in s.as_object().unwrap() {
                        if let Some(val) = map.get(name) {
                            validate(root, s, val, &format!("{at}.{name}"))?;
                        }
                    }
                }
            }
            "additionalProperties" => {
                for (name, val) in v.as_object().into_iter().flatten() {
                    if schema
                        .get("properties")
                        .is_some_and(|p| p.get(name).is_some())
                    {
                        continue;
                    }
                    let here = format!("{at}.{name}");
                    match s {
                        Value::Bool(true) => {}
                        Value::Bool(false) => return Err(format!("{here}: not allowed")),
                        s => validate(root, s, val, &here)?,
                    }
                }
            }
            "items" => {
                for (i, item) in v.as_array().into_iter().flatten().enumerate() {
                    validate(root, s, item, &format!("{at}[{i}]"))?;
                }
            }
            "minItems" => {
                if let Some(a) = v.as_array()
                    && (a.len() as u64) < s.as_u64().unwrap()
                {
                    return fail(format!("fewer than {s} items"));
                }
            }
            "uniqueItems" => {
                if let (Some(a), Some(true)) = (v.as_array(), s.as_bool()) {
                    for (i, x) in a.iter().enumerate() {
                        if a[..i].contains(x) {
                            return fail(format!("item {i} is a duplicate"));
                        }
                    }
                }
            }
            "anyOf" | "oneOf" => {
                let n = s
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|s| validate(root, s, v, at).is_ok())
                    .count();
                if n == 0 || (k == "oneOf" && n > 1) {
                    return fail(format!("matches {n} of {k}"));
                }
            }
            k if NOTES.contains(&k) => {}
            k => panic!("schema keyword {k} is not checked"),
        }
        Ok(())
    }
}
