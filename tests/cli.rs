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
        .stdout("0 findings\n");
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
    for args in [
        &["rules"][..],
        &["explain", "G3101"],
        &["baseline"],
        &["simulate", "--", "true"],
    ] {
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
            "0 findings\nscanned 2 files (github-workflow 1, shell 1)\ngit calls: 1 (0 parse-degraded, 0 via a variable)\nno git reference: 1\nnot scanned: unclassified 1\n",
        );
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
        .args(["--report", "sarif"])
        .assert()
        .code(2);
}
