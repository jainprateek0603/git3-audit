//! G31xx: ref storage. Git 3.0 creates repositories with reftable, so refs,
//! reflogs, HEAD and pseudorefs are no longer files in the git dir.

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FactRule, FixTemplate, Hit, Out, Premise,
    PremiseStatus, RuleMeta, Severity, UnitCtx, change,
};
use crate::analyze::{AccessMode, Event, FileAccess};
use crate::extract::{Lang, Region};
use crate::version::GitVersion;

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git: ALL_GIT,
    }
}

const PSEUDOREFS: &[&str] = &[
    "ORIG_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "AUTO_MERGE",
    "BISECT_EXPECTED_REV",
];

/// The unit keeps to the files backend: every repository it creates asks for
/// `--ref-format=files`, or it is a test Git's framework skips without the
/// `REFFILES` prerequisite.
fn files_backend(u: &UnitCtx<'_>) -> bool {
    let mut pins = u.facts.events.iter().filter_map(|e| match &e.event {
        Event::Init { pins, .. } => Some(pins.ref_format.as_deref() == Some("files")),
        _ => None,
    });
    let pinned = pins.next() == Some(true) && pins.all(|p| p);
    pinned || u.unit.regions.iter().any(|r| r.text.contains("REFFILES"))
}

/// Confidence steps for a unit that checks for reftable itself: it most
/// likely takes this path only without it. Source files are larger, so there
/// the check may be about other code.
fn knows_reftable(u: &UnitCtx<'_>) -> u8 {
    let check = |r: &Region| -> u8 {
        if !r.text.contains("reftable") {
            0
        } else if matches!(r.lang, Lang::Code(_)) {
            1
        } else {
            2
        }
    };
    u.unit.regions.iter().map(check).max().unwrap_or(0)
}

/// Accesses to git-dir paths, with the path inside the git dir.
fn each(u: &UnitCtx<'_>, mut f: impl FnMut(usize, &FileAccess, &str)) {
    if u.facts.regions.iter().all(|r| r.accesses.is_empty()) || files_backend(u) {
        return;
    }
    for (region, facts) in u.facts.regions.iter().enumerate() {
        for a in &facts.accesses {
            if let Some(rel) = a.path.git_rel.as_deref() {
                f(region, a, rel);
            }
        }
    }
}

fn is_write(m: AccessMode) -> bool {
    use AccessMode::*;
    matches!(m, Write | Append | Delete | Move)
}

/// Files the reftable backend replaces. The empty `refs/` directory itself
/// still exists, so `test -d .git/refs` and `mkdir .git/refs` keep working.
/// Clearing stale `*.lock` files finds nothing to do and is harmless.
fn is_ref_file(rel: &str, mode: AccessMode) -> bool {
    if rel.ends_with(".lock") {
        return false;
    }
    if rel == "refs" {
        return !matches!(mode, AccessMode::Exists | AccessMode::Write);
    }
    rel == "packed-refs" || rel == "logs" || rel.starts_with("refs/") || rel.starts_with("logs/")
}

fn is_log(rel: &str) -> bool {
    rel == "logs" || rel.starts_with("logs/")
}

pub(super) static G3101: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3101",
        slug: "refs-file-read",
        title: "reads refs or reflogs as files",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::REFTABLE,
        explain: "Refs and reflogs live in `.git/reftable/`. `.git/refs/heads` is a file, not a directory, and `.git/packed-refs` and `.git/logs/` do not exist, so reading, listing or testing them finds nothing.\n\n\
                  Scripts that create their repositories with `--ref-format=files` are not reported, and a check for reftable in the same script lowers the confidence. A path built in code whose use is not visible is a warning.\n\n\
                  The `.git/refs` directory itself still exists: `test -d .git/refs` and `mkdir .git/refs` keep working and are not reported.",
        fixes: &[
            fix(
                "rev-parse",
                "`git rev-parse -q --verify refs/heads/<branch>`",
            ),
            fix(
                "show-ref",
                "test existence with `git show-ref --verify --quiet refs/heads/<branch>`",
            ),
            fix(
                "for-each-ref",
                "list with `git for-each-ref --format='%(objectname) %(refname)' refs/heads/`",
            ),
            fix("reflog", "`git reflog show <ref>` or `git log -g <ref>`"),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "cat .git/refs/heads/main\n"),
            Example::fires("a.sh", "grep -q v1 \"$GIT_DIR/packed-refs\"\n"),
            Example::fires(
                "a.sh",
                "[ -f .git/refs/heads/$b ] && find .git/refs -type f\n",
            ),
            Example::fires(
                "a.sh",
                "grep x \"$gitdir/packed-refs\" \"$common/packed-refs\"\n",
            ),
            Example::fires("a.sh", "tail -1 $(git rev-parse --git-dir)/logs/HEAD\n"),
            Example::fires(
                "a.py",
                "open(os.path.join(r, '.git', 'refs', 'heads', b))\n",
            ),
            Example::fires("a.ps1", "$sha = Get-Content \"$gitDir/refs/heads/main\"\n"),
            Example::fires(
                "a.ps1",
                "if (Test-Path .git\\packed-refs) { Select-String v1 .git\\packed-refs }\n",
            ),
            Example::fires("Makefile", "REV := $(shell cat .git/refs/heads/main)\n"),
            Example::silent(
                "a.sh",
                "git init --ref-format=files r\ncat r/.git/refs/heads/main\n",
            ),
            Example::silent(
                "t/t1409-packed-refs.sh",
                "if ! test_have_prereq REFFILES\nthen\n  test_done\nfi\ngrep -q '^#' .git/packed-refs\n",
            ),
            Example::silent(
                "a.sh",
                "test -d .git/reftable && exit 0\ncat .git/packed-refs\n",
            ),
            Example::silent("a.sh", "ls .git/refs/heads/main.lock\n"),
            Example::silent("a.sh", "git rev-parse --verify -q refs/heads/main\n"),
            Example::silent("a.sh", "echo .git/refs/heads/x; [ -d .git/refs ]\n"),
            Example::silent("a.sh", "cat .git/FETCH_HEAD .git/config\n"),
            Example::silent("a.sh", "echo $sha > .git/refs/heads/x\n"),
            Example::silent("a.py", "print('.git/refs/heads/main')\n"),
            Example::silent("a.ps1", "Get-Content .git/config # .git/packed-refs\n"),
            Example::silent(
                "Makefile",
                "x:\n\t@echo .git/refs/heads/main # .git/packed-refs\n",
            ),
        ],
    },
    check: |u, out| {
        each(u, |region, a, rel| {
            if is_write(a.mode) || !is_ref_file(rel, a.mode) {
                return;
            }
            let id = match a.mode {
                _ if is_log(rel) => "reflog",
                AccessMode::Exists => "show-ref",
                AccessMode::List => "for-each-ref",
                _ if rel == "packed-refs" => "for-each-ref",
                _ => "rev-parse",
            };
            access(out, u, region, a, id, |p| {
                format!(
                    "`{p}` holds no refs or reflogs in Git 3.0 repositories: they are kept in reftable"
                )
            });
        });
    },
};

pub(super) static G3102: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3102",
        slug: "refs-file-write",
        title: "writes refs or reflogs as files",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::REFTABLE,
        explain: "Refs and reflogs live in `.git/reftable/`. Writing below `.git/refs/heads/` fails with `Not a directory`. Other ref files, such as `.git/refs/tags/v1` or `.git/packed-refs`, can be written, but Git ignores them without an error.",
        fixes: &[
            fix(
                "update-ref",
                "`git update-ref refs/heads/<branch> <commit>` (many at once: `git update-ref --stdin`)",
            ),
            fix(
                "delete",
                "`git update-ref -d <ref>`, `git branch -D <branch>` or `git tag -d <tag>`",
            ),
            fix("rename", "`git branch -m <old> <new>`"),
            fix("reflog", "`git reflog expire` or `git reflog delete`"),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "echo \"$sha\" > .git/refs/heads/x\n"),
            Example::fires("a.sh", "rm .git/refs/tags/v1\n"),
            Example::fires("a.sh", "mv .git/refs/heads/a .git/refs/heads/b\n"),
            Example::fires("a.sh", "sed -i '/old/d' .git/packed-refs\n"),
            Example::fires("a.js", "fs.writeFileSync('.git/refs/heads/x', sha)\n"),
            Example::fires("a.ps1", "Set-Content -Path .git/refs/heads/x -Value $sha\n"),
            Example::fires("Makefile", "clean:\n\t@rm -rf .git/refs/original\n"),
            Example::silent("a.sh", "rm -f .git/refs/remotes/origin/*.lock\n"),
            Example::silent("a.sh", "git update-ref refs/heads/x \"$sha\"\n"),
            Example::silent("a.sh", "git branch -D x; rm -f .git/index.lock\n"),
            Example::silent("a.sh", "cat .git/refs/heads/main > sha.txt\n"),
            Example::silent("a.ps1", "Remove-Item .git/index.lock -Force\n"),
            Example::silent("Makefile", "x:\n\tgit update-ref -d refs/original/x\n"),
        ],
    },
    check: |u, out| {
        each(u, |region, a, rel| {
            if !is_write(a.mode) || !is_ref_file(rel, a.mode) {
                return;
            }
            let id = match a.mode {
                _ if is_log(rel) => "reflog",
                AccessMode::Delete => "delete",
                AccessMode::Move => "rename",
                _ => "update-ref",
            };
            access(out, u, region, a, id, |p| {
                format!(
                    "changing `{p}` fails or is ignored in Git 3.0 repositories: refs and reflogs are kept in reftable"
                )
            });
        });
    },
};

pub(super) static G3103: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3103",
        slug: "head-file-read",
        title: "reads HEAD as a file",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::REFTABLE,
        explain: "HEAD lives in `.git/reftable/`. The file `.git/HEAD` is still there, but it is a stub that always contains `ref: refs/heads/.invalid`.\n\n\
                  Existence checks such as `test -f .git/HEAD` keep working and are not reported. A path built in code whose use is not visible is reported with low confidence, which is hidden by default.",
        fixes: &[
            fix(
                "symbolic-ref",
                "branch: `git symbolic-ref -q --short HEAD` (exit 1 when detached); commit: `git rev-parse HEAD`",
            ),
            FixTemplate {
                id: "show-current",
                text: "branch: `git branch --show-current`",
                replacement: None,
                min_git: GitVersion::new(2, 22, 0),
            },
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "cat .git/HEAD\n"),
            Example::fires("a.sh", "sed 's#ref: refs/heads/##' .git/HEAD\n"),
            Example::fires("a.sh", "read -r h < .git/HEAD\n"),
            Example::fires("a.sh", "read -r h < \"$gitdir/HEAD\"\n"),
            Example::fires("a.py", "h = open('.git/HEAD').read()\n"),
            Example::fires("a.go", "b, _ := os.ReadFile(\".git/HEAD\")\n"),
            Example::fires(
                "a.ps1",
                "$head = [IO.File]::ReadAllText(\"$root/.git/HEAD\")\n",
            ),
            Example::fires(
                "Makefile",
                "version.h: .git/HEAD\n\tcat $(TOP)/.git/HEAD > $@\n",
            ),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    runs-on: windows-latest\n    steps:\n      - shell: pwsh\n        run: |\n          Get-Content .git/HEAD\n",
            ),
            Example::silent("a.sh", "test -f .git/HEAD && [ -e .git/HEAD ]\n"),
            Example::silent("a.sh", "git rev-parse HEAD\n"),
            Example::silent("a.py", "p = os.path.join(d, '.git', 'HEAD')\n"),
            Example::silent("a.sh", "cat .git/FETCH_HEAD .git/MERGE_HEAD\n"),
            Example::silent("a.ps1", "if (Test-Path .git/HEAD) { git rev-parse HEAD }\n"),
            Example::silent(
                "Makefile",
                "version.h: .git/HEAD\n\tgit rev-parse HEAD > $@\n",
            ),
        ],
    },
    check: |u, out| {
        each(u, |region, a, rel| {
            // Existence checks keep working: the stub file is still there.
            if rel == "HEAD" && matches!(a.mode, AccessMode::Read | AccessMode::Unknown) {
                // use not visible: could be an existence check
                let extra = u8::from(a.mode == AccessMode::Unknown);
                let msg = format!(
                    "`{}` always contains `ref: refs/heads/.invalid` in Git 3.0 repositories: HEAD is kept in reftable",
                    a.path.raw
                );
                let minus = u8::from(a.degraded) + extra + knows_reftable(u);
                out.hit(region, &a.span, msg, minus, None);
            }
        });
    },
};

pub(super) static G3104: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3104",
        slug: "head-file-write",
        title: "writes HEAD as a file",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::REFTABLE,
        explain: "HEAD lives in `.git/reftable/`. Overwriting the stub file `.git/HEAD` does not move HEAD, and Git reports no error.",
        fixes: &[
            fix(
                "symbolic-ref",
                "`git symbolic-ref HEAD refs/heads/<branch>`",
            ),
            fix(
                "detach",
                "detached: `git update-ref --no-deref HEAD <commit>`",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "echo \"ref: refs/heads/dev\" > .git/HEAD\n"),
            Example::fires("a.sh", "printf 'ref: %s\\n' \"$r\" > \"$GIT_DIR/HEAD\"\n"),
            Example::fires("a.sh", "sed -i s/master/main/ .git/HEAD\n"),
            Example::fires("a.rb", "File.write('.git/HEAD', ref)\n"),
            Example::fires("a.ps1", "'ref: refs/heads/dev' | Out-File .git/HEAD\n"),
            Example::fires("Makefile", "x:\n\techo 'ref: refs/heads/dev' > .git/HEAD\n"),
            Example::silent("a.sh", "git symbolic-ref HEAD refs/heads/dev\n"),
            Example::silent("a.sh", "cat .git/HEAD > head.txt\n"),
            Example::silent("a.sh", "rm -f .git/HEAD.lock\n"),
            Example::silent("a.ps1", "Write-Host 'ref: x > .git/HEAD'\n"),
        ],
    },
    check: |u, out| {
        each(u, |region, a, rel| {
            if rel == "HEAD" && is_write(a.mode) {
                access(out, u, region, a, "symbolic-ref", |p| {
                    format!(
                        "changing `{p}` does not move HEAD in Git 3.0 repositories, and Git reports no error: HEAD is kept in reftable"
                    )
                });
            }
        });
    },
};

pub(super) static G3105: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3105",
        slug: "pseudoref-file-access",
        title: "uses a pseudoref as a file",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::REFTABLE,
        explain: "`ORIG_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `REBASE_HEAD`, `AUTO_MERGE` and `BISECT_EXPECTED_REV` are refs, so they live in `.git/reftable/` and not in files of their own. Shell prompts and hooks that test for these files stop noticing a cherry-pick, revert or rebase.\n\n\
                  `FETCH_HEAD` and `MERGE_HEAD` are still files, and so is state that is not a ref, such as `MERGE_MSG` or `rebase-merge/`. They are not reported.",
        fixes: &[
            fix(
                "verify",
                "test with `git rev-parse -q --verify <NAME> >/dev/null`",
            ),
            fix("value", "`git rev-parse <NAME>`"),
            fix("delete", "`git update-ref -d <NAME>`"),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "[ -f .git/CHERRY_PICK_HEAD ] && echo picking\n"),
            Example::fires("a.sh", "cat .git/ORIG_HEAD\n"),
            Example::fires(
                "a.sh",
                "# git prompt\nif test -f \"$g/REVERT_HEAD\"; then r=1; fi\n",
            ),
            Example::fires("a.py", "if os.path.exists('.git/REBASE_HEAD'): pass\n"),
            Example::fires("a.sh", "test -e $(git rev-parse --git-path REVERT_HEAD)\n"),
            Example::fires(
                "a.ps1",
                "if (Test-Path \"$gitDir/CHERRY_PICK_HEAD\") { 'busy' }\n",
            ),
            Example::silent("a.sh", "cat .git/FETCH_HEAD; [ -f .git/MERGE_HEAD ]\n"),
            Example::silent("a.sh", "cat .git/MERGE_MSG .git/BISECT_LOG\n"),
            Example::silent(
                "a.sh",
                "[ -d .git/rebase-merge ] || git rev-parse ORIG_HEAD\n",
            ),
            Example::silent("a.ps1", "Test-Path .git/MERGE_MSG\n"),
        ],
    },
    check: |u, out| {
        each(u, |region, a, rel| {
            if PSEUDOREFS.contains(&rel) {
                let id = match a.mode {
                    AccessMode::Read => "value",
                    AccessMode::Delete => "delete",
                    _ => "verify",
                };
                access(out, u, region, a, id, |p| {
                    format!(
                        "`{p}` is not a file in Git 3.0 repositories: {rel} is kept in reftable"
                    )
                });
            }
        });
    },
};

fn access(
    out: &mut Out<'_>,
    u: &UnitCtx<'_>,
    region: usize,
    a: &FileAccess,
    fix: &'static str,
    message: impl Fn(&str) -> String,
) {
    // A path is built, its use is not visible: worth a look, not a failure.
    let severity = (a.mode == AccessMode::Unknown).then_some(Severity::Warning);
    out.sink.push(Hit {
        code: out.code,
        at: At::Region {
            region,
            span: a.span.clone(),
        },
        message: message(&a.path.raw),
        minus: u8::from(a.degraded) + knows_reftable(u),
        fix: Some(fix),
        related: Vec::new(),
        severity,
    });
}
