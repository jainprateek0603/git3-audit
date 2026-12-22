use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;

#[test]
fn version_flag() {
    cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(
            predicate::str::starts_with("0 findings\nscanned 0 files\n")
                .and(predicate::str::contains("does not mean ready")),
        );
}

#[test]
fn scan_missing_path_is_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path().join("nope"))
        .assert()
        .code(2);
}

#[test]
fn unimplemented_subcommands_exit_2() {
    for args in [&["baseline"][..], &["simulate", "--", "true"]] {
        cargo_bin_cmd!("git3-audit")
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("not implemented yet"));
    }
}

#[test]
fn scan_reports_coverage() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".github/workflows")).unwrap();
    std::fs::write(dir.path().join(".github/workflows/ci.yml"), "on: push\n").unwrap();
    std::fs::write(dir.path().join("deploy.sh"), "git init\n").unwrap();
    std::fs::write(dir.path().join("logo.png"), b"\x89PNG").unwrap();
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(
            "0 findings\nscanned 2 files (github-workflow 1, shell 1)\ngit calls: 1 (0 parse-degraded, 0 via a variable)\nno git reference: 1\nnot scanned: unclassified 1\n0 findings does not mean ready for Git 3.0: only known patterns in the files above are checked, so also run your tests with Git 3.0 defaults\n",
        );
}

#[test]
fn rules_lists_every_rule() {
    let out = cargo_bin_cmd!("git3-audit").arg("rules").assert().code(0);
    let text = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    for r in git3_audit::rules::RULES {
        let m = r.meta();
        let line = text.lines().find(|l| l.starts_with(m.code)).unwrap();
        assert!(line.contains(m.slug) && line.contains(m.title), "{line}");
    }
    assert!(text.contains("20 rules."), "{text}");
}

#[test]
fn explain_takes_code_or_name() {
    let run = |id: &str| {
        let out = cargo_bin_cmd!("git3-audit")
            .args(["explain", id])
            .assert()
            .code(0);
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
    cargo_bin_cmd!("git3-audit")
        .args(["explain", "G9999"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(
            predicate::str::contains("unknown rule \"G9999\"")
                .and(predicate::str::contains("git3-audit rules")),
        );
    cargo_bin_cmd!("git3-audit").arg("explain").assert().code(2);
}

#[test]
fn min_git_picks_the_fix() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.sh"), "git log | git name-rev --stdin\n").unwrap();
    let fix = |args: &[&str]| {
        let out = cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .args(["--min-git", "new"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("invalid Git version"));
    cargo_bin_cmd!("git3-audit")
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
    w("Makefile", b"all:\n\tgit whatchanged\n");
    w("bad.yml", b"x: [\n]\ny:\n  - run: git log\n");
    w("lossy.sh", b"echo \xff; git log; cat .git/HEAD\n");
    w("bin.sh", b"\0\0");
    w("README.md", b"git\n");
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("rules: 19 run, 1 off in the config\n")
                .and(predicate::str::contains("(makefile 1, shell 1, yaml 1)"))
                .and(predicate::str::contains("partly scanned: makefile 1 "))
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
        let mut c = cargo_bin_cmd!("git3-audit");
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
    cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("unknown field `fail-on`"));
    // --no-config skips the tree's own (untrusted) file.
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .arg("--no-config")
        .assert()
        .code(0);
    // --config replaces it.
    let trusted = dir.path().join("trusted.toml");
    std::fs::write(&trusted, "fail_on = \"warning\"\n").unwrap();
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .arg("--config")
        .arg(&trusted)
        .assert()
        .code(0);
    cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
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
    let out = cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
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
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .args(["--report", "json", "--report", "human"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("only one --report"));
    cargo_bin_cmd!("git3-audit")
        .arg("scan")
        .arg(dir.path())
        .args(["--report", "github"])
        .assert()
        .code(2);
}

/// URIs start at the repository root, also when a folder of it is scanned.
#[test]
fn sarif_paths_are_relative_to_the_repository() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    std::fs::create_dir_all(dir.path().join("ci/my jobs")).unwrap();
    std::fs::write(dir.path().join("ci/my jobs/a.sh"), "cat .git/HEAD\n").unwrap();
    let uri = |path: &str| {
        let out = cargo_bin_cmd!("git3-audit")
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
