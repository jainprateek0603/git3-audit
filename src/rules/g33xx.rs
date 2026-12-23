//! G33xx: default branch. Git 3.0 names the first branch of `git init`
//! `main`, so a script that inits a repository and then uses local `master`
//! breaks unless it pins the name.
//!
//! Sequence rule over unit events (arch §6.3): each event is matched to the
//! latest repository created in the unit that holds its directory.

use std::ops::Range;

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FactRule, FixTemplate, Hit, Out, Premise,
    PremiseStatus, RuleMeta, Severity, UnitCtx, change,
    seq::{self, local_path},
};
use crate::analyze::{Cwd, Event, EventAt, GitCall, Word};
use crate::version::GitVersion;

const fn since(id: &'static str, text: &'static str, min_git: GitVersion) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git,
    }
}

/// Subcommands whose arguments are revisions or branch names.
const REV_SUBS: &[&str] = &[
    "log",
    "rev-parse",
    "rev-list",
    "merge",
    "merge-base",
    "rebase",
    "reset",
    "diff",
    "show",
    "show-ref",
    "format-patch",
];

/// `master`, `refs/heads/master`, `master~2`, `x..master`, `master:path`.
fn names_master(t: &str) -> bool {
    if t.starts_with('-') {
        return false;
    }
    t.trim_start_matches('^')
        .split("..")
        .map(|p| p.trim_start_matches('.'))
        .any(|p| {
            let p = p.split(['~', '^', '@', ':']).next().unwrap_or(p);
            matches!(p, "master" | "heads/master" | "refs/heads/master")
        })
}

/// A repository created in the unit.
struct Repo {
    dir: Cwd,
    /// Where it was created.
    region: usize,
    span: Range<usize>,
    /// `git init` without a pinned branch (`git clone` repos are fine).
    unpinned: bool,
    bare: bool,
    /// `master` was created explicitly (`checkout -b`, `branch -m`, a push
    /// into it, …), anywhere in the unit.
    has_master: bool,
    /// Event index of the first fetch or pull into it.
    fetched: Option<usize>,
    /// A bare repo received a branch other than `main`, and no `main`.
    other_branch: bool,
    got_main: bool,
}

/// Latest repo holding `dir`: `(index, maybe)`.
fn repo_of(repos: &[Repo], dir: &Cwd) -> Option<(usize, bool)> {
    seq::repo_of(repos, |r| &r.dir, dir)
}

/// Directory a remote word names, when it is a local path or a remote
/// added in the unit with one.
fn remote_dir(remote: &str, at: &Cwd, remotes: &[(String, Cwd)]) -> Option<Cwd> {
    if let Some((_, d)) = remotes.iter().rev().find(|(n, _)| n == remote) {
        return Some(d.clone());
    }
    local_path(remote).then(|| at.join_str(remote))
}

/// Source side of a push refspec.
fn push_src(r: &str) -> &str {
    let r = r.trim_start_matches('+');
    r.split_once(':').map_or(r, |(s, _)| s)
}

/// Destination branch of a push refspec, when static (`HEAD` alone is not).
fn push_dst(r: &str) -> Option<&str> {
    let r = r.trim_start_matches('+');
    let d = r.split_once(':').map_or(r, |(_, d)| d);
    let d = d.strip_prefix("refs/heads/").unwrap_or(d);
    (!d.is_empty() && d != "HEAD" && !d.contains('$')).then_some(d)
}

fn word_for(g: &GitCall, pred: impl Fn(&str) -> bool) -> Option<&Word> {
    g.args
        .iter()
        .take_while(|w| !w.is("--"))
        .find(|w| w.text.as_deref().is_some_and(&pred))
}

const CHECKOUT_VALUE_OPTS: &[&str] = &[
    "-b",
    "-B",
    "--orphan",
    "-c",
    "-C",
    "--create",
    "--force-create",
    "--conflict",
    "--pathspec-from-file",
];

/// Local `master` this call needs, if any: (word, needs the branch itself
/// rather than a start point, so a fetched remote branch would do).
fn master_use(g: &GitCall) -> Option<(&Word, bool)> {
    let sub = g.sub_text()?;
    match sub {
        "checkout" | "switch" => {
            let creates = g.has_flag(&[
                "-b",
                "-B",
                "-c",
                "-C",
                "--orphan",
                "--create",
                "--force-create",
            ]) || g.args.iter().any(|w| {
                w.text
                    .as_deref()
                    .is_some_and(|t| t.starts_with("--create=") || t.starts_with("--orphan="))
            });
            let first = *g.positionals(CHECKOUT_VALUE_OPTS).first()?;
            names_master(first.text.as_deref()?).then_some((first, !creates))
        }
        "branch" if g.has_flag(&["-u"]) || g.opt_value(&["--set-upstream-to"]).is_some() => {
            let pos = g.positionals(&["-u", "--set-upstream-to"]);
            let w = pos.into_iter().find(|w| w.is("master"))?;
            Some((w, false))
        }
        // `show-ref` asks which refs exist: in a repository filled by a fetch,
        // no local `master` is a normal answer in every version.
        s if REV_SUBS.contains(&s) => word_for(g, names_master).map(|w| (w, s == "show-ref")),
        _ => None,
    }
}

/// `symbolic-ref HEAD refs/heads/master`, `update-ref refs/heads/master …`.
fn creates_master(g: &GitCall) -> bool {
    match g.sub_text() {
        Some("symbolic-ref" | "update-ref") => g
            .args
            .iter()
            .any(|w| w.is("refs/heads/master") || w.is("master")),
        _ => false,
    }
}

const INIT_NOTE: &str = "the repository is created here without a pinned branch";

fn report(
    out: &mut Out<'_>,
    at: &EventAt,
    span: Range<usize>,
    repo: &Repo,
    minus: u8,
    message: String,
) {
    out.sink.push(Hit {
        code: out.code,
        at: At::Region {
            region: at.region,
            span,
        },
        message,
        minus,
        fix: None,
        related: vec![(
            At::Region {
                region: repo.region,
                span: repo.span.clone(),
            },
            INIT_NOTE.to_string(),
        )],
        severity: None,
    });
}

fn check(u: &UnitCtx<'_>, out: &mut Out<'_>) {
    let events = &u.facts.events;
    let inits = events.iter().any(|e| matches!(e.event, Event::Init { .. }));
    if !inits || u.sourced.get().branch {
        return;
    }
    let git = |e: &EventAt| e.git.map(|i| &u.facts.regions[e.region].git_calls[i]);
    let mut repos: Vec<Repo> = Vec::new();
    let mut remotes: Vec<(String, Cwd)> = Vec::new();
    // Pass 1: repositories, what is created in them, (c) clones.
    let mut of: Vec<Option<(usize, bool)>> = Vec::with_capacity(events.len());
    for (k, e) in events.iter().enumerate() {
        match &e.event {
            Event::Init { repo, bare, pins } => repos.push(Repo {
                dir: repo.clone(),
                region: e.region,
                span: e.span.clone(),
                unpinned: pins.branch.is_none(),
                bare: *bare,
                has_master: false,
                fetched: None,
                other_branch: false,
                got_main: false,
            }),
            Event::Clone { url, repo, .. } => {
                let src = url
                    .as_deref()
                    .and_then(|u| remote_dir(u, &e.cwd, &remotes))
                    .and_then(|d| repo_of(&repos, &d).filter(|(_, maybe)| !maybe));
                if let Some((i, _)) = src {
                    let r = &repos[i];
                    if r.bare && r.unpinned && r.other_branch && !r.got_main {
                        let msg = "clones a bare repository whose HEAD names `main` (the Git 3.0 \
                                   first branch) but that only received other branches: the \
                                   clone has no checkout"
                            .to_string();
                        report(out, e, e.span.clone(), r, 1, msg);
                    }
                }
                repos.push(Repo {
                    dir: repo.clone(),
                    region: e.region,
                    span: e.span.clone(),
                    unpinned: false,
                    bare: false,
                    has_master: true,
                    fetched: Some(k),
                    other_branch: false,
                    got_main: false,
                });
            }
            Event::RemoteAdd {
                name: Some(n),
                url: Some(url),
            } if local_path(url) => remotes.push((n.clone(), e.cwd.join_str(url))),
            Event::Push {
                remote: Some(remote),
                refspecs,
            } => {
                let target = remote_dir(remote, &e.cwd, &remotes)
                    .and_then(|d| repo_of(&repos, &d).filter(|(_, maybe)| !maybe));
                if let Some((i, _)) = target {
                    for d in refspecs.iter().filter_map(|r| push_dst(r)) {
                        let r = &mut repos[i];
                        match d {
                            "main" => r.got_main = true,
                            "master" => {
                                r.has_master = true;
                                r.other_branch = true;
                            }
                            _ => r.other_branch = true,
                        }
                    }
                }
            }
            _ => {}
        }
        let here = repo_of(&repos, &e.cwd);
        of.push(here);
        let Some((i, maybe)) = here else { continue };
        match &e.event {
            Event::BranchCreate { name } if name.as_deref().is_none_or(|n| n == "master") => {
                if !maybe {
                    repos[i].has_master = true;
                }
            }
            Event::Fetch { .. } | Event::Pull { .. } => {
                repos[i].fetched.get_or_insert(k);
            }
            _ if git(e).is_some_and(creates_master) && !maybe => repos[i].has_master = true,
            _ => {}
        }
    }
    // Pass 2: local `master` in an unpinned init's repository.
    for (k, e) in events.iter().enumerate() {
        let (Some((i, maybe)), Some(g)) = (of[k], git(e)) else {
            continue;
        };
        let repo = &repos[i];
        if !repo.unpinned || repo.has_master || matches!(e.event, Event::Init { .. }) {
            continue;
        }
        let minus = u8::from(maybe) + u8::from(g.dynamic_exe) + u8::from(g.globals.unknown);
        if let Event::Push { refspecs, .. } = &e.event {
            for r in refspecs.iter().filter(|r| names_master(push_src(r))) {
                let span = g
                    .args
                    .iter()
                    .find(|w| w.display() == r)
                    .map_or_else(|| g.span.clone(), |w| w.span.clone());
                let msg = format!(
                    "`git push … {r}` pushes local `master`, but under Git 3.0 the first branch of \
                     this repository's `git init` is `main`"
                );
                report(out, e, span, repo, minus, msg);
            }
            continue;
        }
        let Some((w, branch_itself)) = master_use(g) else {
            continue;
        };
        if branch_itself && repo.fetched.is_some_and(|f| f < k) {
            continue; // checkout's remote-branch guess creates it
        }
        let msg = format!(
            "`{}` names local `master`, but under Git 3.0 the first branch of this \
             repository's `git init` is `main`",
            w.display()
        );
        report(out, e, w.span.clone(), repo, minus, msg);
    }
}

pub(super) static G3301: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3301",
        slug: "master-after-unpinned-init",
        title: "`master` after `git init` without a pinned branch",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::MAIN,
        explain: "The first branch of a new repository is `main`, so `master` does not exist after `git init` unless the script creates or pins it. Commands that name local `master` then fail.\n\n\
                  The rule follows the repositories a script or CI job creates. Destinations (`HEAD:master`), remote branches (`origin/master`) and cloned repositories are not reported. When it is unclear whether a command runs in the new repository, the confidence is medium.",
        fixes: &[
            since(
                "pin",
                "pin the branch: `git -c init.defaultBranch=master init` (portable; ignored before 2.28, where the default is already `master`)",
                ALL_GIT,
            ),
            since(
                "pin-b",
                "pin the branch: `git init -b master`",
                GitVersion::new(2, 28, 0),
            ),
            since(
                "detect",
                "stop hard-coding the name: `b=$(git symbolic-ref --short HEAD)`, then use `$b`",
                ALL_GIT,
            ),
            since(
                "main",
                "adopt `main` and pin it: `git init -b main`",
                GitVersion::new(2, 28, 0),
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                "deploy.sh",
                "git init site && cd site && git add -A && git commit -m x && git push origin master\n",
            ),
            Example::fires(
                "a.sh",
                "git init r\ngit -C r commit --allow-empty -m x\ngit -C r log master\n",
            ),
            Example::fires(
                "a.sh",
                "cd \"$WORK\"\ngit init\ngit commit --allow-empty -m x\ngit checkout master\n",
            ),
            Example::fires(
                ".github/workflows/pages.yml",
                "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          cd dist && git init\n          git add -A && git commit -m deploy\n          git push -f \"$REMOTE\" master:gh-pages\n",
            ),
            Example::fires(
                "a.sh",
                "git init --bare srv.git\ngit init w && cd w && git commit --allow-empty -m x\ngit push ../srv.git HEAD:trunk\ncd .. && git clone srv.git copy\n",
            ),
            Example::fires(
                "a.sh",
                "git init r && cd r && git rev-parse --verify refs/heads/master\n",
            ),
            Example::fires(
                "a.ps1",
                "git init site\nSet-Location site\ngit commit --allow-empty -m x\ngit push origin master\n",
            ),
            Example::fires(
                "Makefile",
                "deploy:\n\tcd dist && git init && git add -A && \\\n\t  git commit -m x && git push origin master\n",
            ),
            Example::silent("a.sh", "git init -b master r && git -C r log master\n"),
            Example::silent(
                "a.sh",
                "git config --global init.defaultBranch master\ngit init r && cd r && git push origin master\n",
            ),
            Example::silent(
                "a.sh",
                "git init r && cd r && git checkout -b master && git push origin master\n",
            ),
            Example::silent(
                "a.sh",
                "git init site && cd site && git commit --allow-empty -m x && git push origin HEAD:master\n",
            ),
            Example::silent(
                "a.sh",
                "git init r && cd r && git remote add origin \"$URL\" && git fetch origin && git checkout master && git log origin/master\n",
            ),
            Example::silent(
                "install.sh",
                "git init \"$DIR\"\ngit --git-dir=\"$DIR/.git\" fetch origin tag \"$V\" --depth=1\nif [ -n \"$(git --git-dir=\"$DIR/.git\" show-ref refs/heads/master)\" ]; then echo old; fi\n",
            ),
            Example::silent(
                "a.sh",
                "git clone \"$URL\" r && cd r && git checkout master\n",
            ),
            Example::silent("a.sh", "git checkout master && git push origin master\n"),
            Example::silent("a.sh", "git init r\ncd other && git log master # not r\n"),
            Example::silent("a.ps1", "git init -b master site\ngit -C site log master\n"),
            Example::silent("Makefile", "x:\n\tcd a && git init\n\tgit log master\n"),
        ],
    },
    check,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_spellings() {
        for t in [
            "master",
            "refs/heads/master",
            "master~2",
            "x..master",
            "^master",
            "master:a",
            "a...master",
        ] {
            assert!(names_master(t), "{t}");
        }
        for t in [
            "origin/master",
            "masters",
            "--master",
            "main",
            "refs/remotes/origin/master",
        ] {
            assert!(!names_master(t), "{t}");
        }
        assert_eq!(push_src("+master:gh-pages"), "master");
        assert_eq!(push_dst("HEAD:refs/heads/x"), Some("x"));
        assert_eq!(push_dst("HEAD"), None);
        assert!(local_path("../srv.git") && local_path("srv.git"));
        assert!(
            !local_path("git@host:o/r.git") && !local_path("https://h/r") && !local_path("origin")
        );
    }

    #[test]
    fn finding_points_at_master_and_the_init() {
        let f =
            crate::engine::scan_text("a.sh", "git init site\ncd site\ngit push origin master\n");
        let f: Vec<_> = f.iter().filter(|f| f.code == "G3301").collect();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].start.line, f[0].start.column), (3, 17));
        assert_eq!(f[0].related[0].start.line, 1);
        assert_eq!(f[0].confidence, Confidence::High);
        assert_eq!(f[0].fix.map(|x| x.id), Some("pin"));
    }

    #[test]
    fn unknown_dir_is_medium() {
        let f = crate::engine::scan_text("a.sh", "git init site\ncd \"$X\"\ngit log master\n");
        let f: Vec<_> = f.iter().filter(|f| f.code == "G3301").collect();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].confidence, Confidence::Medium);
    }
}
