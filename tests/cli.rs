use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;

/// The tests run in GitHub Actions too, which changes the output.
fn git3_audit() -> assert_cmd::Command {
    let mut c = cargo_bin_cmd!("git3-audit");
    c.env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_STEP_SUMMARY");
    c
}

#[test]
fn version_flag() {
    git3_audit()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with(concat!(
            "git3-audit ",
            env!("CARGO_PKG_VERSION")
        )));
}

#[test]
fn scan_empty_dir_is_clean() {
    let dir = tempfile::tempdir().unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(
            predicate::str::starts_with("0 findings\nrules: 21 run")
                .and(predicate::str::contains("\nscanned 0 files\n"))
                .and(predicate::str::contains("does not mean ready")),
        );
}

#[test]
fn scan_missing_path_is_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path().join("nope"))
        .assert()
        .code(2);
}

const OFF: &str = "5 off by default (G3204, G3205, G3206, G3207, G3801)";

#[test]
fn scan_reports_coverage() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".github/workflows")).unwrap();
    std::fs::write(dir.path().join(".github/workflows/ci.yml"), "on: push\n").unwrap();
    std::fs::write(dir.path().join("deploy.sh"), "git init\n").unwrap();
    std::fs::write(dir.path().join("logo.png"), b"\x89PNG").unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(
            "0 findings\nrules: 21 run (only notes by default: G3602), 5 off by default (G3204, G3205, G3206, G3207, G3801)\nscanned 2 files (github-workflow 1, shell 1)\ngit calls: 1 (0 parse-degraded, 0 via a variable)\nno git reference: 1\nnot scanned: unclassified 1\n0 findings does not mean ready for Git 3.0: only known patterns in the files above are checked, so also run your tests with Git 3.0 defaults: git3-audit simulate -- <your test command>\n",
        );
}

#[test]
fn rules_lists_every_rule() {
    let out = git3_audit().arg("rules").assert().code(0);
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    for r in git3_audit::rules::RULES {
        let m = r.meta();
        let line = text.lines().find(|l| l.starts_with(m.code)).unwrap();
        assert!(line.contains(m.slug) && line.contains(m.title), "{line}");
    }
    assert!(text.contains("26 rules."), "{text}");
}

#[test]
fn explain_takes_code_or_name() {
    let run = |id: &str| {
        let out = git3_audit().args(["explain", id]).assert().code(0);
        String::from_utf8(out.get_output().stdout.clone()).unwrap()
    };
    let text = run("G3701");
    assert!(text.starts_with("# G3701 `init-then-fetch-hash-mismatch`"));
    assert!(text.contains("(Git 2.27+)") && text.contains("Not reported:"));
    assert_eq!(text, run("g3701"));
    assert_eq!(text, run("init-then-fetch-hash-mismatch"));
}

#[test]
fn explain_unknown_rule_is_usage_error() {
    git3_audit()
        .args(["explain", "G9999"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(
            predicate::str::contains("unknown rule \"G9999\"")
                .and(predicate::str::contains("git3-audit rules")),
        );
    git3_audit().arg("explain").assert().code(2);
}

#[test]
fn min_git_picks_the_fix() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.sh"), "git log | git name-rev --stdin\n").unwrap();
    let fix = |args: &[&str]| {
        let out = git3_audit()
            .arg("scan")
            .arg(dir.path())
            .args(["--report", "json"])
            .args(args)
            .assert()
            .code(1);
        let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        let f = &v["findings"][0];
        (
            f["fix"]["id"].as_str().unwrap().to_string(),
            f["also"][0]["id"].as_str().unwrap().to_string(),
        )
    };
    let (old, new) = (
        ("detect".to_string(), "annotate-stdin".to_string()),
        ("annotate-stdin".to_string(), "detect".to_string()),
    );
    assert_eq!(fix(&[]), old, "default 2.25 < 2.36");
    assert_eq!(fix(&["--min-git", "2.35.9"]), old);
    assert_eq!(fix(&["--min-git", "2.36"]), new);
    std::fs::write(
        dir.path().join(".git3-audit.toml"),
        "min_git_version = \"2.40\"\n",
    )
    .unwrap();
    assert_eq!(fix(&[]), new, "from the config");
    assert_eq!(fix(&["--min-git", "2.30"]), old, "the flag wins");
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .args(["--min-git", "new"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("invalid Git version"));
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .args(["--min-git", "2.36"])
        .assert()
        .code(1)
        .stdout(
            predicate::str::contains("fix (Git 2.36+): `git name-rev --annotate-stdin`")
                .and(predicate::str::contains("other fixes: detect (any Git)")),
        );
}

#[test]
fn footer_names_every_gap() {
    let dir = tempfile::tempdir().unwrap();
    let w = |p: &str, b: &[u8]| std::fs::write(dir.path().join(p), b).unwrap();
    w(".git3-audit.toml", b"[rules]\nG3103 = \"off\"\n");
    w("Makefile", b"all:\n\tgit log\n");
    w("bad.yml", b"x: [\n]\ny:\n  - run: git log\n");
    w("lossy.sh", b"echo \xff; git log; cat .git/HEAD\n");
    w("bin.sh", b"\0\0");
    w("README.md", b"git\n");
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains(format!(
                "rules: 20 run (only notes by default: G3602), 1 off in the config, {OFF}\n"
            ))
            .and(predicate::str::contains("(makefile 1, shell 1, yaml 1)"))
            .and(predicate::str::contains("not fully parsed: 1 "))
            .and(predicate::str::contains("binary 1, docs 1"))
            .and(predicate::str::contains("1 file(s) not valid UTF-8"))
            .and(predicate::str::contains("0 findings does not mean ready")),
        )
        .stderr(predicate::str::contains("note[yaml-parse]: bad.yml"));
}

/// A Dockerfile parser is source code, not a Dockerfile (G3501 misfired).
#[test]
fn source_named_after_dockerfile_is_code() {
    let dir = tempfile::tempdir().unwrap();
    let text = "FROM alpine\nRUN git clone https://github.com/git/git && make -C git install\n";
    std::fs::write(
        dir.path().join("dockerfile.rs"),
        format!("const T: &str = r#\"{text}\"#;\n"),
    )
    .unwrap();
    let scan = || {
        let mut c = git3_audit();
        c.arg("scan").arg(dir.path());
        c.assert()
    };
    scan().code(0).stdout(predicate::str::contains("(code 1)"));
    std::fs::write(dir.path().join("Dockerfile.dev"), text).unwrap();
    scan()
        .code(1)
        .stdout(predicate::str::contains("error[G3501]"));
}

#[test]
fn findings_exit_1_and_respect_fail_on() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.sh"),
        "cat .git/HEAD\ngit config core.preferSymlinkRefs true\n",
    )
    .unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(1)
        .stdout(
            predicate::str::contains("error[G3103]")
                .and(predicate::str::contains("git symbolic-ref -q --short HEAD"))
                .and(predicate::str::contains("warning[G3407]"))
                .and(predicate::str::contains("2 findings")),
        );
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .args(["--fail-on", "never"])
        .assert()
        .code(0);
}

#[test]
fn bad_config_is_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".git3-audit.toml"), "fail-on = \"error\"\n").unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("unknown field `fail-on`"));
    // --no-config skips the tree's own (untrusted) file.
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .arg("--no-config")
        .assert()
        .code(0);
    // --config replaces it.
    let trusted = dir.path().join("trusted.toml");
    std::fs::write(&trusted, "fail_on = \"warning\"\n").unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .arg("--config")
        .arg(&trusted)
        .assert()
        .code(0);
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .arg("--config")
        .arg(dir.path().join("missing.toml"))
        .assert()
        .code(2);
}

#[test]
fn unknown_rule_in_config_warns() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".git3-audit.toml"),
        "[rules]\nG1234 = \"off\"\n",
    )
    .unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stderr(predicate::str::contains("unknown rule \"G1234\""));
}

#[test]
fn json_report_to_stdout_and_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("deploy.sh"), "git init\n").unwrap();
    let out = git3_audit()
        .arg("scan")
        .arg(dir.path())
        .args(["--report", "json"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["summary"]["files_scanned"], 1);
    assert_eq!(v["summary"]["git_calls"], 1);

    let file = dir.path().join("out.json");
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .arg("--report")
        .arg(format!("json={}", file.display()))
        .assert()
        .code(0)
        .stdout("");
    let saved = std::fs::read(&file).unwrap();
    assert_eq!(saved, out, "same bytes to file and stdout");
}

#[test]
fn report_flag_errors() {
    let dir = tempfile::tempdir().unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .args(["--report", "json", "--report", "human"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("only one --report"));
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .args(["--report", "xml"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("gitlab)"));
    // A report that cannot be written.
    std::fs::write(dir.path().join("a.sh"), "git init\n").unwrap();
    for report in ["json", "human", "sarif", "github", "gitlab"] {
        let to = dir.path().join("no such dir").join("r");
        git3_audit()
            .arg("scan")
            .arg(dir.path())
            .arg(format!("--report={report}={}", to.display()))
            .assert()
            .code(2)
            .stderr(predicate::str::contains("error: cannot write "));
    }
}

/// Annotations on stdout, table appended to the summary file.
#[test]
fn github_report_and_step_summary() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
    std::fs::create_dir_all(dir.path().join("repo/ci")).unwrap();
    std::fs::write(
        dir.path().join("repo/ci/a.sh"),
        "cat .git/HEAD # ::error::x ##[error]y\n",
    )
    .unwrap();
    let summary = dir.path().join("summary.md");
    std::fs::write(&summary, "earlier").unwrap();
    let scan = |file: Option<&std::path::Path>| {
        let mut c = git3_audit();
        c.arg("scan")
            .arg(dir.path().join("repo/ci"))
            .args(["--report", "github"]);
        if let Some(f) = file {
            c.env("GITHUB_STEP_SUMMARY", f);
        }
        c.assert()
    };
    let annotation = predicate::str::contains(
        "\n::error file=ci/a.sh,line=1,endLine=1,col=5,endColumn=14,title=G3103%3A ",
    );
    scan(Some(&summary))
        .code(1)
        .stdout(annotation.clone())
        .stderr("");
    let text = std::fs::read_to_string(&summary).unwrap();
    assert!(text.starts_with("earlier\n## git3-audit"), "{text}");
    assert!(text.contains("| `ci/a.sh:1:5` |"), "{text}");
    // Outside GitHub Actions: the same output, and a note.
    scan(None)
        .code(1)
        .stdout(annotation)
        .stderr(predicate::str::contains("GITHUB_STEP_SUMMARY is not set"));
    // No room left: the file stays as it is.
    std::fs::write(&summary, vec![b'x'; 1_000_000]).unwrap();
    scan(Some(&summary))
        .code(1)
        .stderr(predicate::str::contains("no step summary"));
    assert_eq!(std::fs::metadata(&summary).unwrap().len(), 1_000_000);
    scan(Some(dir.path()))
        .code(2)
        .stderr(predicate::str::contains("cannot write"));
}

/// The other reports run no workflow command either.
#[test]
fn reports_in_github_actions_run_no_commands() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.sh"),
        "x='\n::error::fake\n' cat .git/HEAD # ##[error]fake\n",
    )
    .unwrap();
    let out = |report: &str| {
        let a = git3_audit()
            .arg("scan")
            .arg(dir.path())
            .args(["--report", report])
            .env("GITHUB_ACTIONS", "true")
            .assert()
            .code(1);
        String::from_utf8(a.get_output().stdout.clone()).unwrap()
    };
    let human = out("human");
    let first = human.lines().next().unwrap();
    let token = first.strip_prefix("::stop-commands::").unwrap();
    assert!(token.len() == 32 && human.ends_with(&format!("\n::{token}::\n")));
    assert!(human.contains("##[error]fake"));
    for report in ["json", "sarif"] {
        assert!(!out(report).contains("##["));
    }
    // The error quotes the repository's own config file.
    std::fs::write(
        dir.path().join(".git3-audit.toml"),
        "x = 1 # ##[error]fake\n",
    )
    .unwrap();
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("fake").and(predicate::str::contains("##[").not()));
}

/// URIs start at the repository root, also when a folder of it is scanned.
#[test]
fn sarif_paths_are_relative_to_the_repository() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    std::fs::create_dir_all(dir.path().join("ci/my jobs")).unwrap();
    std::fs::write(dir.path().join("ci/my jobs/a.sh"), "cat .git/HEAD\n").unwrap();
    let uri = |path: &str| {
        let out = git3_audit()
            .arg("scan")
            .arg(dir.path().join(path))
            .args(["--report", "sarif"])
            .assert()
            .code(1);
        let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        v["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(uri(""), "ci/my%20jobs/a.sh");
    assert_eq!(uri("ci"), "ci/my%20jobs/a.sh");
    assert_eq!(uri("ci/my jobs"), "ci/my%20jobs/a.sh");
}

/// Paths start at the repository root, ignored findings are left out, and the
/// file is written although the scan fails.
#[test]
fn gitlab_report_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    for sub in ["a", "b"] {
        std::fs::create_dir_all(dir.path().join(sub).join("my jobs")).unwrap();
        std::fs::write(
            dir.path().join(sub).join("my jobs/x.sh"),
            "cat .git/HEAD\ncat .git/HEAD\ncat .git/HEAD # git3-audit: ignore[G3103] known\n",
        )
        .unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let scan = |path: &str| -> Vec<(String, u64, String)> {
        let file = out.path().join("gl.json");
        git3_audit()
            .arg("scan")
            .arg(dir.path().join(path))
            .arg(format!("--report=gitlab={}", file.display()))
            .assert()
            .code(1)
            .stdout("");
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(bytes[0], b'[');
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["location"]["path"].as_str().unwrap().to_string(),
                    i["location"]["lines"]["begin"].as_u64().unwrap(),
                    i["fingerprint"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    let places = |v: &[(String, u64, String)]| -> Vec<(String, u64)> {
        v.iter().map(|i| (i.0.clone(), i.1)).collect()
    };
    let (a, b) = (scan("a"), scan("b"));
    assert_eq!(
        places(&a),
        [("a/my jobs/x.sh".into(), 1), ("a/my jobs/x.sh".into(), 2)]
    );
    assert_eq!(places(&scan("")), [places(&a), places(&b)].concat());
    // GitLab merges the reports of several jobs by fingerprint.
    let prints: std::collections::HashSet<_> = a.iter().chain(&b).map(|i| &i.2).collect();
    assert_eq!(prints.len(), 4);
}

/// Write, scan, add a finding, fix one, write again.
#[test]
fn baseline_round_trip_in_every_report() {
    let dir = tempfile::tempdir().unwrap();
    let w = |p: &str, t: &str| std::fs::write(dir.path().join(p), t).unwrap();
    w("a.sh", "cat .git/HEAD\ncat .git/HEAD\n");
    let file = dir.path().join(".git3-audit-baseline.json");
    let write = |out: &'static str| {
        git3_audit()
            .arg("baseline")
            .arg(dir.path())
            .assert()
            .code(0)
            .stdout(predicate::str::contains(out));
        std::fs::read_to_string(&file).unwrap()
    };
    let first = write("wrote 2 findings to ");
    assert_eq!(first, write("(0 added, 0 removed)"));
    let scan = |report: &str, args: &[&str]| {
        let mut c = git3_audit();
        c.arg("scan")
            .arg(dir.path())
            .args(["--report", report, "--fail-on", "note", "--baseline"])
            .arg(&file)
            .args(args);
        c.assert()
    };
    let json = |a: assert_cmd::assert::Assert| -> serde_json::Value {
        serde_json::from_slice(&a.get_output().stdout).unwrap()
    };
    // Known findings only: every report is empty, and the run passes.
    w("a.sh", "# moved\n\ncat .git/HEAD\ncat  .git/HEAD\n");
    for report in ["human", "github"] {
        scan(report, &[]).code(0).stdout(
            predicate::str::contains(
                "0 findings\nsuppressed: 2 (config 0, inline 0, baseline 2)\n",
            )
            .and(predicate::str::contains("G3103").not()),
        );
    }
    let v = json(scan("json", &[]).code(0));
    assert_eq!(v["findings"].as_array().unwrap().len(), 0);
    assert_eq!(v["summary"]["suppressed"]["baseline"], 2);
    assert_eq!(v["summary"]["baseline"]["fixed"], 0);
    let v = json(scan("sarif", &[]).code(0));
    assert_eq!(v["runs"][0]["results"].as_array().unwrap().len(), 0);
    assert_eq!(v["runs"][0]["properties"]["suppressedBaseline"], 2);
    assert_eq!(json(scan("gitlab", &[]).code(0)), serde_json::json!([]));
    let v = json(scan("sarif", &["--sarif-suppressed"]).code(0));
    let s = &v["runs"][0]["results"][1]["suppressions"][0];
    assert_eq!(s["kind"], "external");
    assert_eq!(s["justification"], "known finding, listed in the baseline");

    // One fixed, one new: only the new one is reported.
    w("a.sh", "cat .git/HEAD\n");
    w("b.sh", "echo x > .git/HEAD\n");
    let gone = "baseline: 1 of 2 entries no longer match a finding";
    scan("human", &[]).code(1).stdout(
        predicate::str::contains("error[G3104]")
            .and(predicate::str::contains("error[G3103]").not())
            .and(predicate::str::contains(gone)),
    );
    scan("github", &[]).code(1).stdout(
        predicate::str::contains("\n::error file=b.sh,")
            .and(predicate::str::contains("::error file=a.sh").not())
            .and(predicate::str::contains(gone)),
    );
    assert_eq!(
        json(scan("json", &[]).code(1))["summary"]["baseline"]["fixed"],
        1
    );
    let v = json(scan("sarif", &[]).code(1));
    assert_eq!(v["runs"][0]["results"][0]["ruleId"], "G3104");
    assert_eq!(v["runs"][0]["properties"]["baselineFixed"], 1);
    let v = json(scan("gitlab", &[]).code(1));
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["check_name"], "G3104");
    write("wrote 2 findings to ");
    write("(0 added, 0 removed)");
    scan("human", &[]).code(0);
    // The file for one folder does not fit another.
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    w("sub/z.sh", "cat .git/HEAD\n");
    git3_audit()
        .arg("scan")
        .arg(dir.path().join("sub"))
        .arg("--baseline")
        .arg(&file)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("written for another folder?"));
}

#[test]
fn bad_baseline_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.sh"), "git log\n").unwrap();
    let scan = |file: &str| {
        git3_audit()
            .arg("scan")
            .arg(dir.path())
            .arg("--baseline")
            .arg(dir.path().join(file))
            .assert()
            .code(2)
            .stdout("")
    };
    scan("missing.json").stderr(predicate::str::contains("cannot read "));
    // The message quotes the file; the runner must not take it for a command.
    let bad =
        "{\"kind\":\"git3-audit-baseline\",\"schema_version\":1,\"##[error]x\\n::error::y\":1}";
    std::fs::write(dir.path().join("bad.json"), bad).unwrap();
    scan("bad.json").stderr(
        predicate::str::contains("bad.json: invalid baseline: ")
            .and(predicate::str::contains("##[").not())
            .and(predicate::str::contains("\n::error").not()),
    );
    // `baseline` replaces a baseline, not another file.
    git3_audit()
        .arg("baseline")
        .arg(dir.path())
        .arg("-o")
        .arg(dir.path().join("a.sh"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not overwritten"));
    let kept = std::fs::read_to_string(dir.path().join("a.sh")).unwrap();
    assert_eq!(kept, "git log\n");
}

#[test]
fn files_from_stdin_and_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("ci")).unwrap();
    for p in ["a.sh", "ci/b.sh", "ci/c d.sh"] {
        std::fs::write(dir.path().join(p), "cat .git/HEAD\n").unwrap();
    }
    std::fs::write(
        dir.path().join(".git3-audit.toml"),
        "[[ignore]]\npaths = [\"x\"]\n",
    )
    .unwrap();
    let scan = |from: &str, stdin: &str| {
        let a = git3_audit()
            .arg("scan")
            .arg(dir.path())
            .args(["--report", "json", "--report-unused-ignores"])
            .arg("--files-from")
            .arg(from)
            .write_stdin(stdin)
            .assert();
        let out = a.get_output();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let err = String::from_utf8(out.stderr.clone()).unwrap();
        (out.status.code().unwrap(), v, err)
    };
    let paths = |v: &serde_json::Value| -> Vec<String> {
        let all = v["findings"].as_array().unwrap();
        all.iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect()
    };
    let (code, v, _) = scan("-", "ci/c d.sh\r\ngone.sh\r\n");
    assert_eq!((code, paths(&v)), (1, vec!["ci/c d.sh".to_string()]));
    assert_eq!(v["summary"]["skipped"]["missing"], 1);
    let (_, v, _) = scan("-", "a.sh\0ci/b.sh\0");
    assert_eq!(paths(&v), ["a.sh", "ci/b.sh"]);
    let (code, v, _) = scan("-", "");
    assert_eq!((code, v["summary"]["files_scanned"].as_u64()), (0, Some(0)));
    let (_, _, err) = scan("-", "src/a.sh\n");
    assert!(err.contains("none of the 1 files in the --files-from list exists"));
    // Outside: named, not read, and no workflow command.
    let (code, v, err) = scan("-", "../x\0/y\n::error::z##[error]q\0");
    assert_eq!(code, 0);
    assert_eq!(v["summary"]["skipped"]["outside-root"], 2);
    assert!(err.starts_with("warning[outside-root]: listed path is not below the scan root: ../x"));
    assert!(!err.contains("\n::") && !err.contains("##["), "{err}");
    assert!(err.contains("note[not-checked]: .git3-audit.toml: "));
    // From a file; a missing one is an error.
    let list = dir.path().join("list.txt");
    std::fs::write(&list, "./ci/../a.sh\n").unwrap();
    assert_eq!(paths(&scan(list.to_str().unwrap(), "").1), ["a.sh"]);
    git3_audit()
        .arg("scan")
        .arg(dir.path())
        .arg("--files-from")
        .arg(dir.path().join("nope"))
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot read "));
}

/// Ignore comments work in PowerShell and Makefiles, and text that only looks
/// like one (here-strings, `define` blocks) is no unused comment.
#[test]
fn ignore_comments_in_powershell_and_makefiles() {
    let dir = tempfile::tempdir().unwrap();
    let w = |p: &str, t: &str| std::fs::write(dir.path().join(p), t).unwrap();
    let hidden = "gc .git/HEAD # git3-audit: ignore[G3103] a\n<# git3-audit: ignore[G3103] b #>\ngc .git/HEAD\n";
    let text = "$t = @'\n# git3-audit: ignore[G3103]\nx # git3-audit: ignore\n'@\n";
    w("a.ps1", &format!("{hidden}{text}"));
    w(
        "Makefile",
        "x:\n\t@cat .git/HEAD # git3-audit: ignore[G3103] a\n\t@# git3-audit: ignore[G3103] b\n\tcat .git/HEAD\ndefine T\n# git3-audit: ignore[G3103]\nx # git3-audit: ignore\nendef\ndefine R\n\tcat .git/HEAD # git3-audit: ignore[G3103]\nendef\n",
    );
    let scan = || {
        git3_audit()
            .arg("scan")
            .arg(dir.path())
            .args(["--report-unused-ignores", "--deny-blanket-ignores"])
            .assert()
    };
    scan()
        .code(0)
        .stdout(predicate::str::contains("unused ignores: 0\n"))
        .stderr("");
    w("b.ps1", "git log # git3-audit: ignore[G3103]\n");
    w("b.mk", "x:\n\tgit log # git3-audit: ignore[G3103]\n");
    scan()
        .stdout(predicate::str::contains("unused ignores: 2 "))
        .stderr(
            predicate::str::contains("b.ps1: line 1").and(predicate::str::contains("b.mk: line 2")),
        );
}

#[test]
fn ignore_checks() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.sh"),
        "cat .git/HEAD # git3-audit: ignore\ngit log # git3-audit: ignore[G3101, ##[error]x]\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".git3-audit.toml"),
        "[[ignore]]\nrules = [\"G3101\"]\npaths = [\"old/\"]\n",
    )
    .unwrap();
    let scan = |args: &[&str]| {
        let mut c = git3_audit();
        c.arg("scan").arg(dir.path()).args(args);
        c.assert()
    };
    scan(&[])
        .code(0)
        .stderr(predicate::str::contains("note[blanket-ignore]: a.sh: "));
    // Only a report: the exit code stays.
    scan(&["--report-unused-ignores"])
        .code(0)
        .stdout(predicate::str::contains("unused ignores: 3 (see "))
        .stderr(
            predicate::str::contains(
                "warning[unused-ignore]: a.sh: line 2: ignore[G3101] matches no finding",
            )
            .and(predicate::str::contains("names no known rule"))
            .and(predicate::str::contains("##[").not())
            .and(predicate::str::contains(
                "warning[unused-ignore]: .git3-audit.toml: line 1: this [[ignore]] entry matches no finding (G3101 in `old/`)",
            )),
        );
    for report in ["human", "github"] {
        scan(&[
            "--deny-blanket-ignores",
            "--fail-on",
            "never",
            "--report",
            report,
        ])
        .code(1)
        .stdout(predicate::str::contains(
            "failed: 1 ignore comment without rule IDs",
        ))
        .stderr(predicate::str::contains(
            "error[denied-ignore]: a.sh: line 1: ",
        ));
    }
    let out = scan(&["--deny-blanket-ignores", "--report", "sarif"]).code(1);
    let v: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let n = &v["runs"][0]["invocations"][0]["toolExecutionNotifications"][0];
    assert_eq!(n["descriptor"]["id"], "denied-ignore");
    assert_eq!(n["level"], "error");
    scan(&["--deny-blanket-ignores", "--no-inline-ignores"]).code(2);
}

/// Off, note and on mean the same in all reports, baselines and ignore checks.
#[test]
fn default_states_in_every_report() {
    let dir = tempfile::tempdir().unwrap();
    let write = |p: &str, t: &str| {
        let path = dir.path().join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, t).unwrap();
    };
    let length = "[ ${#sha} -eq 40 ] # git3-audit: ignore[G3204] SHA-1 only\n";
    write("a.sh", &format!("[ ${{#sha}} -eq 40 ]\n{length}"));
    write("x.git/HEAD", "ref: refs/heads/main\n");
    write("x.git/objects/.gitkeep", "");
    write("x.git/refs/.gitkeep", "");
    let entry = "[[ignore]]\nrules = [\"G3204\"]\npaths = [\"gone.sh\"]\n";
    let on = "[rules]\nG3204 = \"on\"\nG3602 = \"on\"\n";
    let run = |args: &[&str], code: i32| {
        let mut c = git3_audit();
        c.arg("scan").arg(dir.path()).args(args);
        let out = c.env_remove("GITHUB_STEP_SUMMARY").assert().code(code);
        let out = out.get_output();
        (
            String::from_utf8(out.stdout.clone()).unwrap(),
            String::from_utf8(out.stderr.clone()).unwrap(),
        )
    };
    let json = |args: &[&str], code: i32| -> serde_json::Value {
        let args = [&["--report", "json"], args].concat();
        serde_json::from_str(&run(&args, code).0).unwrap()
    };
    let codes = |v: &serde_json::Value| -> Vec<String> {
        let all = v["findings"].as_array().unwrap().iter();
        all.map(|f| {
            let s = |k: &str| f[k].as_str().unwrap().to_string();
            format!("{} {} {}", s("code"), s("severity"), s("path"))
        })
        .collect()
    };
    let sarif = |code: i32| {
        let args = ["--report", "sarif", "--fail-on", "warning"];
        let v: serde_json::Value = serde_json::from_str(&run(&args, code).0).unwrap();
        let run = &v["runs"][0];
        let has = |id: &str| {
            let rules = run["tool"]["driver"]["rules"].as_array().unwrap();
            let rule = rules.iter().find(|r| r["id"] == id);
            rule.map(|r| {
                r["defaultConfiguration"]["level"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
        };
        let levels: Vec<String> = run["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["level"].as_str().unwrap().to_string())
            .collect();
        (has("G3204"), has("G3602"), levels)
    };
    let some = |s: &str| Some(s.to_string());

    // default: G3204 is off, G3602 reports a note
    write(".git3-audit.toml", entry);
    let v = json(&["--fail-on", "warning", "--report-unused-ignores"], 0);
    assert_eq!(codes(&v), ["G3602 note x.git/HEAD"]);
    let s = &v["summary"];
    assert_eq!(s["unused_ignores"], 0, "nobody looked");
    assert_eq!((&s["rules_run"], &s["rules_off"]), (&21.into(), &5.into()));
    assert_eq!(s["rules_off_by_default"][0], "G3204");
    assert_eq!(s["rules_note_by_default"][0], "G3602");
    assert_eq!(sarif(0), (None, some("note"), vec!["note".to_string()]));
    let github = run(&["--report", "github"], 0).0;
    assert!(github.contains("::notice ") && !github.contains("::warning "));
    let human = run(&[], 0).0;
    assert!(
        human.contains("note[G3602]") && human.contains(OFF),
        "{human}"
    );
    assert!(
        human.contains("to ignore: an `[[ignore]]` entry"),
        "{human}"
    );

    // on: both are warnings
    write(".git3-audit.toml", &format!("{on}{entry}"));
    let v = json(&["--fail-on", "warning", "--report-unused-ignores"], 1);
    assert_eq!(
        codes(&v),
        ["G3204 warning a.sh", "G3602 warning x.git/HEAD"]
    );
    assert_eq!(v["summary"]["suppressed"]["inline"], 1);
    assert_eq!(v["summary"]["unused_ignores"], 1, "gone.sh");
    let both = vec!["warning".to_string(); 2];
    assert_eq!(sarif(1), (some("warning"), some("warning"), both));
    let github = run(&["--report", "github"], 0).0;
    assert_eq!(github.matches("\n::warning ").count(), 2, "{github}");
    assert!(run(&[], 0).0.contains("4 off by default (G3205,"));

    // an ignore entry for the folder, and a list without the repository
    let folder = "[[ignore]]\nrules = [\"G3602\"]\npaths = [\"x.git/\"]\n";
    write(".git3-audit.toml", &format!("{on}{folder}"));
    let v = json(&["--report-unused-ignores"], 0);
    assert_eq!(codes(&v), ["G3204 warning a.sh"]);
    assert_eq!(v["summary"]["suppressed"]["config"], 1);
    assert_eq!(v["summary"]["unused_ignores"], 0);
    write(".git3-audit.toml", on);
    write("list", "a.sh\nx.git/refs/.gitkeep\n");
    let list = dir.path().join("list");
    let v = json(&["--files-from", list.to_str().unwrap()], 0);
    assert_eq!(codes(&v), ["G3204 warning a.sh"]);

    // a baseline of both, then with G3204 off again, then without the folder
    git3_audit()
        .arg("baseline")
        .arg(dir.path())
        .assert()
        .code(0);
    let file = dir.path().join(".git3-audit-baseline.json");
    let known = ["--baseline", file.to_str().unwrap()];
    let fixed = |v: &serde_json::Value| v["summary"]["baseline"]["fixed"].clone();
    let v = json(&known, 0);
    assert_eq!((codes(&v).len(), fixed(&v)), (0, 0.into()));
    write(".git3-audit.toml", "");
    let v = json(&known, 0);
    assert_eq!(
        (codes(&v).len(), fixed(&v)),
        (0, 0.into()),
        "off is not fixed"
    );
    std::fs::remove_dir_all(dir.path().join("x.git/objects")).unwrap();
    assert_eq!(fixed(&json(&known, 0)), 1, "no repository any more");
}
