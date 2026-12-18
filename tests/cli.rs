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
