//! G36xx: bare repository discovery. Git 3.0 sets
//! `safe.bareRepository=explicit`: a git command run inside a bare
//! repository fails unless the repository is named (`--git-dir`, `GIT_DIR`).
//!
//! Sequence rule over unit events: the effective directory of each git call
//! (cwd plus `-C`) is compared with the bare repositories the unit creates,
//! and with directory names ending in `.git`.

use std::path::Path;

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FileCtx, FixTemplate, Hit, Out, Premise,
    PremiseStatus, Rule, RuleMeta, Severity, Sink, TREE, TreeHit, UnitCtx, change,
};
use crate::analyze::{ConfigScope, Cwd, Event, GitCall};
use crate::discover::TreeFact;
use crate::source::Source;

/// A unit rule that also needs the file (hooks are exempt).
pub(super) struct BareRule {
    meta: RuleMeta,
}

impl Rule for BareRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_unit(&self, file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink) {
        check(
            file,
            unit,
            &mut Out {
                code: self.meta.code,
                sink,
            },
        );
    }
}

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git: ALL_GIT,
    }
}

/// Hook names Git runs with `GIT_DIR` exported (githooks(5)).
const HOOKS: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

/// Git exports `GIT_DIR` to hooks, so they never discover.
fn is_hook(rel: &str) -> bool {
    let mut parts: Vec<&str> = rel.split('/').collect();
    let name = parts.pop().unwrap_or(rel);
    let stem = name.split('.').next().unwrap_or(name);
    parts
        .iter()
        .any(|d| matches!(*d, "hooks" | ".githooks" | "git-hooks" | ".husky"))
        || (HOOKS.contains(&stem) && !name.ends_with(".yml") && !name.ends_with(".yaml"))
}

/// Commands that do not look for a repository (probe: G3601 premise).
fn discovers(g: &GitCall) -> bool {
    let Some(sub) = g.sub_text() else {
        return false; // `git --version`, `git -C x` alone
    };
    match sub {
        "init" | "clone" | "version" | "help" => false,
        "config" => !g.has_flag(&["--global", "--system", "-f", "--file"]),
        "ls-remote" => !g
            .positionals(&["--upload-pack", "-o", "--server-option", "--sort"])
            .first()
            .and_then(|w| w.text.as_deref())
            .is_some_and(|u| u.contains(['/', ':', '\\']) || u.starts_with('.')),
        _ => true,
    }
}

/// `-c safe.bareRepository=all` (or a dynamic value) allows it.
fn allows(v: Option<Option<&str>>) -> bool {
    v.is_some_and(|v| v.is_none_or(|v| v.eq_ignore_ascii_case("all")))
}

/// Names the repository explicitly or allows bare discovery.
fn explicit(g: &GitCall) -> bool {
    g.globals.git_dir.is_some()
        || g.globals.bare
        || g.env_value("GIT_DIR").is_some()
        || allows(g.config("safe.bareRepository"))
}

fn last_dir(d: &Cwd) -> Option<&str> {
    match d {
        Cwd::Known(p) => p.rsplit('/').next().filter(|s| !s.is_empty()),
        Cwd::Unknown => None,
    }
}

fn check(file: &FileCtx<'_>, u: &UnitCtx<'_>, out: &mut Out<'_>) {
    if is_hook(file.rel) {
        return;
    }
    // (dir, bare, region, span) of repositories created in the unit
    let mut repos: Vec<(Cwd, bool, usize, std::ops::Range<usize>)> = Vec::new();
    let mut git_dir_exported = false;
    let mut allowed = false;
    let mut region = usize::MAX;
    for e in &u.facts.events {
        if e.region != region {
            region = e.region;
            if u.unit.regions[region].new_session {
                git_dir_exported = false;
            }
        }
        match &e.event {
            Event::Init { repo, bare, .. } => {
                repos.push((repo.clone(), *bare, e.region, e.span.clone()));
                continue;
            }
            Event::Clone {
                repo, bare, mirror, ..
            } => {
                repos.push((repo.clone(), *bare || *mirror, e.region, e.span.clone()));
                continue;
            }
            Event::EnvSet { key, .. } if key == "GIT_DIR" => git_dir_exported = true,
            Event::ConfigSet {
                key: Some(k),
                value,
                scope: ConfigScope::Global | ConfigScope::System,
            } if k == "safe.barerepository" => allowed = allows(Some(value.as_deref())),
            _ => {}
        }
        let Some(g) = e.git.map(|i| &u.facts.regions[e.region].git_calls[i]) else {
            continue;
        };
        if git_dir_exported || allowed || explicit(g) || !discovers(g) {
            continue;
        }
        let created = repos
            .iter()
            .rev()
            .find(|(d, ..)| e.cwd.inside(d) == Some(true));
        let (minus, related) = match created {
            Some((_, false, ..)) => continue,
            Some((_, true, r, span)) => (
                0,
                vec![(
                    At::Region {
                        region: *r,
                        span: span.clone(),
                    },
                    "the bare repository is created here".to_string(),
                )],
            ),
            None => match last_dir(&e.cwd) {
                Some(n) if n.len() > 4 && n.ends_with(".git") => (1, Vec::new()),
                _ => continue,
            },
        };
        let Cwd::Known(dir) = &e.cwd else { continue };
        if u.sourced.get().bare_allowed {
            return;
        }
        // `git init --bare` where the script started: there is no path to name.
        let place = if dir.is_empty() {
            "the bare repository in the current directory".to_string()
        } else {
            format!("the bare repository `{dir}`")
        };
        let minus = minus + u8::from(g.dynamic_exe) + u8::from(g.globals.unknown);
        out.sink.push(Hit {
            code: out.code,
            at: At::Region {
                region: e.region,
                span: g.span.clone(),
            },
            message: format!(
                "runs inside {place} without naming it; Git 3.0 \
                 (`safe.bareRepository=explicit`) refuses to discover bare repositories"
            ),
            minus,
            fix: None,
            related,
            severity: None,
        });
    }
}

pub(super) static G3601: BareRule = BareRule {
    meta: RuleMeta {
        code: "G3601",
        slug: "bare-repo-implicit-discovery",
        title: "git command inside a bare repository without naming it",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::BARE,
        explain: "`safe.bareRepository` changes its default from `all` to `explicit`: Git refuses to use a bare repository that it only found through the current directory or `-C`, with `fatal: cannot use bare repository`.\n\n\
                  The confidence is high for bare repositories created in the same script or job, and medium when only a name ending in `.git` suggests one. Hooks are not reported, because Git sets `GIT_DIR` for them.",
        fixes: &[
            fix(
                "git-dir",
                "name the repository: `git --git-dir=X <cmd>` or `GIT_DIR=X git <cmd>`",
            ),
            fix(
                "allow",
                "for trusted repositories only: `git -c safe.bareRepository=all -C X <cmd>` (ignored before 2.38, where discovery is allowed anyway)",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                "a.sh",
                "git init --bare srv.git\ngit -C srv.git config receive.denyNonFastForwards true\n",
            ),
            Example::fires(
                "a.sh",
                "git clone --mirror \"$URL\" m.git\ncd m.git && git remote update --prune\n",
            ),
            Example::fires("a.sh", "cd /srv/git/app.git\ngit log --oneline -5\n"),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: git init --bare fixture.git && git -C fixture.git symbolic-ref HEAD refs/heads/main\n",
            ),
            Example::fires(
                "a.ps1",
                "git init --bare srv.git\nPush-Location srv.git\ngit config receive.denyNonFastForwards true\nPop-Location\n",
            ),
            Example::fires(
                "Makefile",
                "x:\n\tgit init --bare srv.git\n\tgit -C srv.git config http.receivepack true\n",
            ),
            Example::silent(
                "a.sh",
                "git init --bare srv.git\ngit --git-dir=srv.git config receive.denyNonFastForwards true\n",
            ),
            Example::silent("a.sh", "cd srv.git && GIT_DIR=. git log\n"),
            Example::silent(
                "a.sh",
                "git config --global safe.bareRepository all\ngit -C srv.git log\n",
            ),
            Example::silent(
                "a.sh",
                "cd srv.git && git init -q ../n && git ls-remote ../src\n",
            ),
            Example::silent("hooks/post-receive", "cd /srv/site.git && git log -1\n"),
            Example::silent("a.sh", "git clone \"$URL\" app.git && git -C app.git log\n"),
            Example::silent("a.sh", "git -C repo/.git log\n"),
            Example::silent(
                "a.ps1",
                "git init --bare srv.git\ngit --git-dir srv.git log\n",
            ),
        ],
    },
};

/// A bare repository that is part of the scanned tree.
pub(super) struct EmbeddedRule {
    meta: RuleMeta,
}

/// Longest `config` or `HEAD` that is read.
const REPO_FILE_MAX: u64 = 64 << 10;

impl Rule for EmbeddedRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_tree(&self, root: &Path, fact: &TreeFact) -> Option<TreeHit> {
        let TreeFact::BareRepo { rel } = fact;
        let read = |name: &str| {
            let file = Source::load(&root.join(rel).join(name), REPO_FILE_MAX);
            file.map(|s| s.text).unwrap_or_default()
        };
        // Otherwise Git does not take the folder for a repository.
        let head = read("HEAD");
        let id = head.trim();
        let detached = matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
        if !head.starts_with("ref:") && !detached {
            return None;
        }
        // The Git directory of a repository with files, under another name:
        // tests rename it to `.git` before they use it.
        let renamed = read("config").lines().any(|l| {
            let l: String = l.split_whitespace().collect();
            l.eq_ignore_ascii_case("bare=false")
        });
        Some(TreeHit {
            rel: format!("{rel}/HEAD"),
            hit: Hit {
                code: self.meta.code,
                at: At::File(0..head.trim_end().len()),
                message: format!(
                    "`{rel}` is a bare repository; Git 3.0 does not use it for commands that only run inside it"
                ),
                minus: if renamed { 2 } else { 0 },
                fix: None,
                related: Vec::new(),
                severity: None,
            },
        })
    }
}

pub(super) static G3602: EmbeddedRule = EmbeddedRule {
    meta: RuleMeta {
        code: "G3602",
        slug: "embedded-bare-repo",
        title: "bare repository inside the tree",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::High,
        default: DefaultState::Note,
        change: change::BARE,
        explain: "With `safe.bareRepository=explicit`, Git refuses a bare repository that it finds only because a command runs inside it (`cd fixtures/x.git && git log`, `git -C fixtures/x.git log`). Naming it still works, and so do `git clone` and `git fetch` from its path. The rule sees the repository, not how it is used, so check the scripts and tests that use it.\n\n\
                  A folder counts when it has a valid `HEAD`, `objects/` and `refs/` and is not called `.git`. When its `config` says `bare = false`, it is the Git directory of a normal repository under another name, which tests usually rename before use; the confidence is then low.",
        fixes: &[
            fix(
                "git-dir",
                "name the repository in each command: `git --git-dir=<dir> …`, or `GIT_DIR=<dir>` in the environment",
            ),
            fix(
                "create-in-test",
                "create it when the tests run instead of committing it: `git init --bare \"$tmp/x.git\"`, and still use `--git-dir`",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                TREE,
                "tests/data/x.git/HEAD: ref: refs/heads/main\ntests/data/x.git/config\ntests/data/x.git/objects/info/packs\ntests/data/x.git/refs/heads/.gitkeep\n",
            ),
            Example::fires(
                TREE,
                "fixtures/remote/HEAD: ref: refs/heads/main\nfixtures/remote/objects/.gitkeep\nfixtures/remote/refs/.gitkeep\n",
            ),
            Example::fires(
                TREE,
                "detached.git/HEAD: 83baae61804e65cc73a7201a7252750c76066a30\ndetached.git/config: bare = true\ndetached.git/objects/.gitkeep\ndetached.git/refs/.gitkeep\n",
            ),
            Example::silent(
                TREE,
                "tests/data/gitted/HEAD: ref: refs/heads/main\ntests/data/gitted/config: bare = false\ntests/data/gitted/objects/.gitkeep\ntests/data/gitted/refs/.gitkeep\n",
            ),
            Example::silent(
                TREE,
                "docs/HEAD: Page header\ndocs/objects/a.txt\ndocs/refs/b.txt\n",
            ),
            Example::silent(
                TREE,
                "x.git/HEAD: ref: refs/heads/main\nx.git/refs/.gitkeep\n",
            ),
        ],
    },
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_are_recognised() {
        assert!(is_hook("hooks/post-receive"));
        assert!(is_hook(".husky/pre-commit"));
        assert!(is_hook("deploy/update"));
        assert!(!is_hook("scripts/deploy.sh"));
    }

    #[test]
    fn created_bare_repo_is_high_with_related() {
        let f = crate::engine::scan_text("a.sh", "git init --bare b.git\ncd b.git\ngit gc\n");
        let f: Vec<_> = f.iter().filter(|f| f.code == "G3601").collect();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].confidence, Confidence::High);
        assert_eq!(f[0].start.line, 3);
        assert_eq!(f[0].related[0].start.line, 1);
        assert!(f[0].message.contains("the bare repository `b.git` without"));
        let f = crate::engine::scan_text("a.sh", "git init --bare\ngit gc\n");
        let f: Vec<_> = f.iter().filter(|f| f.code == "G3601").collect();
        assert!(
            f[0].message
                .starts_with("runs inside the bare repository in the current directory without")
        );
        let f = crate::engine::scan_text("a.sh", "git -C x.git gc\n");
        let f: Vec<_> = f.iter().filter(|f| f.code == "G3601").collect();
        assert_eq!(f[0].confidence, Confidence::Medium);
        let f = crate::engine::scan_text("a.sh", "export GIT_DIR=b.git\ngit -C b.git gc\n");
        assert!(f.iter().all(|f| f.code != "G3601"));
    }
}
