//! G37xx: hash mismatch between a fresh `git init` and a remote. Git 3.0
//! creates SHA-256 repositories, which can neither fetch from nor push to the
//! SHA-1 repositories most servers host. `git clone` adopts the remote's format.
//!
//! Sequence rules over unit events: each fetch or push is matched to the
//! repository created in the unit that holds its directory, and its remote to
//! the URLs configured in the unit. Remotes created in the unit share the new
//! default, so they are left out.

use std::ops::Range;

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FileCtx, FixTemplate, Hit, Premise,
    PremiseStatus, Rule, RuleMeta, Severity, Sink, UnitCtx, change,
    seq::{self, local_path, scp_like},
};
use crate::analyze::{Cwd, Event, EventAt, GitCall, program};
use crate::classify::FileKind;
use crate::version::GitVersion;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Fetch,
    Push,
}

/// Needs the file too: `env:` keys and Dockerfile `ENV` pin the format.
pub(super) struct NetRule {
    meta: RuleMeta,
    direction: Direction,
}

impl Rule for NetRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_unit(&self, file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink) {
        check(self, file, unit, sink);
    }
}

/// A repository created in the unit.
struct Repo {
    dir: Cwd,
    /// Directory argument as written (`$tmp/srv`), to match dynamic remotes.
    raw: Option<String>,
    region: usize,
    span: Range<usize>,
    /// `git init` without a pinned object format.
    unpinned: bool,
    /// Made by `git init --bare`: a server for other repos of the unit.
    init_bare: bool,
}

/// One spelling for `${X}/r`, `"$X"/r` and `$X/r/`.
fn norm_dynamic(s: &str) -> String {
    let s = s.replace(['{', '}', '"', '\''], "");
    s.trim_end_matches('/').to_string()
}

/// `file://` URLs and `$PWD/x` are paths.
fn as_path(u: &str) -> &str {
    let u = u.strip_prefix("file://").unwrap_or(u);
    ["$PWD/", "${PWD}/", "$(pwd)/"]
        .iter()
        .find_map(|p| u.strip_prefix(p))
        .unwrap_or(u)
}

/// `https://…`, `ssh://…`, `git@host:o/r`, `host:o/r`.
fn is_url(u: &str) -> bool {
    !u.starts_with("file://")
        && (u.contains("://") || (scp_like(u) && !u.starts_with('$')) || u.starts_with("git@"))
}

/// `$REPO_URL`, `${REMOTE}`: a variable whose name says it holds a URL.
fn url_variable(u: &str) -> bool {
    let Some(name) = u.strip_prefix('$') else {
        return false;
    };
    let name = name.trim_start_matches('{').to_ascii_lowercase();
    let end = name
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(name.len());
    let name = &name[..end];
    // `$SERVER_URL/x` is a URL; `$REPO/x` may be a path, `$REPO_DIR` is one
    (!u.contains('/') || ["url", "uri"].iter().any(|w| name.contains(w)))
        && ["dir", "path"].iter().all(|w| !name.contains(w))
        && ["url", "uri", "remote", "repo"]
            .iter()
            .any(|w| name.contains(w))
}

/// What the unit says about a remote.
enum Remote {
    /// Created in the unit (or possibly so): same default format.
    Ours,
    /// Somewhere else; confidence steps to subtract.
    Elsewhere(u8),
}

fn resolve(remote: &str, at: &Cwd, client: usize, repos: &[Repo], helper: bool) -> Remote {
    if is_url(remote) {
        return Remote::Elsewhere(0);
    }
    let path = as_path(remote);
    let raw = norm_dynamic(path);
    if repos.iter().any(|r| r.raw.as_deref() == Some(raw.as_str())) {
        return Remote::Ours;
    }
    if local_path(path) {
        let dir = at.join_str(path);
        let ours = repos
            .iter()
            .enumerate()
            .any(|(i, r)| match dir.same(&r.dir) {
                Some(same) => same,
                // unknown directories: another repo of the unit may be it
                None => i != client,
            });
        return if ours {
            Remote::Ours
        } else {
            Remote::Elsewhere(1)
        };
    }
    // A name or variable the unit does not explain, next to a server repo made
    // in the same unit or by a sourced helper (test suites): most likely that
    // one. The client itself can be bare too and explains nothing.
    let served = |(i, r): (usize, &Repo)| i != client && r.init_bare;
    if helper || repos.iter().enumerate().any(served) {
        return Remote::Ours;
    }
    Remote::Elsewhere(u8::from(!url_variable(remote)))
}

/// `env: GIT_DEFAULT_HASH: sha1` in YAML, `ENV GIT_DEFAULT_HASH=sha1` in a
/// Dockerfile and `export GIT_DEFAULT_HASH = sha1` in a Makefile. Coarse: one
/// pin anywhere covers the whole file.
fn pinned_by_file(file: &FileCtx<'_>) -> bool {
    let env = |line: &str| -> bool {
        match file.kind {
            FileKind::Dockerfile => {
                line.get(..4)
                    .is_some_and(|k| k.eq_ignore_ascii_case("ENV ") || k.starts_with("GIT_"))
                    && (line.contains("GIT_DEFAULT_HASH")
                        || line
                            .to_ascii_lowercase()
                            .contains("init.defaultobjectformat"))
            }
            FileKind::Makefile => line
                .strip_prefix("export ")
                .is_some_and(|l| l.trim_start().starts_with("GIT_DEFAULT_HASH")),
            FileKind::GhaWorkflow
            | FileKind::GhaAction
            | FileKind::GitlabCi
            | FileKind::CiYaml(_)
            | FileKind::GenericYaml => {
                let line = line.trim_start_matches(['-', ' ', '"', '\'']);
                line.starts_with("GIT_DEFAULT_HASH:")
                    || (line.starts_with("GIT_CONFIG_KEY_")
                        && line
                            .to_ascii_lowercase()
                            .contains("init.defaultobjectformat"))
            }
            _ => false,
        }
    };
    file.source.text.lines().any(|l| env(l.trim_start()))
}

/// Remote configured in a repo: `(repo index, name, url)`.
type Configured = (Option<usize>, String, String);

/// `remote add`, `remote set-url`, `config remote.<name>.url`.
fn configured(e: &EventAt, g: Option<&GitCall>) -> Option<(String, String)> {
    match &e.event {
        Event::RemoteAdd {
            name: Some(n),
            url: Some(u),
        } => Some((n.clone(), u.clone())),
        Event::ConfigSet {
            key: Some(k),
            value,
            ..
        } => {
            let name = k.strip_prefix("remote.")?.strip_suffix(".url")?;
            let value = value.clone().or_else(|| {
                let w = g?.args.last()?;
                Some(w.display().to_string())
            })?;
            Some((name.to_string(), value))
        }
        _ => {
            let g = g.filter(|g| g.sub_text() == Some("remote"))?;
            let pos = g.positionals(&[]);
            if !pos.first()?.is("set-url") {
                return None;
            }
            Some((
                pos.get(1)?.display().to_string(),
                pos.get(2)?.display().to_string(),
            ))
        }
    }
}

/// Remote a fetch or push talks to, when the event is one for `direction`.
fn network(e: &EventAt, g: &GitCall, direction: Direction) -> Option<String> {
    let default = |r: &Option<String>| r.clone().unwrap_or_else(|| "origin".to_string());
    match (&e.event, direction) {
        (Event::Fetch { remote, .. } | Event::Pull { remote, .. }, Direction::Fetch) => {
            Some(default(remote))
        }
        (Event::RemoteAdd { url: Some(u), .. }, Direction::Fetch)
            if g.has_flag(&["-f", "--fetch"]) =>
        {
            Some(u.clone())
        }
        (Event::Push { remote, .. }, Direction::Push) => {
            // `push --repo=URL` names the remote without a positional
            let opt = g.opt_value(&["--repo"]).flatten().map(String::from);
            Some(default(&remote.clone().or(opt)))
        }
        _ => None,
    }
}

/// Repository `--git-dir` names: `$DIR/.git` after `git init "$DIR"`.
fn by_git_dir(repos: &[Repo], git_dir: &str, at: &Cwd) -> Option<usize> {
    let raw = norm_dynamic(as_path(git_dir));
    let top = match raw.as_str() {
        ".git" => ".",
        r => r.strip_suffix("/.git").unwrap_or(r),
    };
    repos.iter().rposition(|r| {
        r.raw.as_deref() == Some(top)
            || (!top.contains('$') && at.join_str(top).same(&r.dir) == Some(true))
    })
}

fn init_dir(g: Option<&GitCall>) -> Option<String> {
    let g = g?;
    let pos = g.positionals(&[
        "-b",
        "--initial-branch",
        "--template",
        "--separate-git-dir",
        "--object-format",
        "--ref-format",
        "--ref-storage-format",
    ]);
    let w = pos.first().copied().or(g.globals.dirs.last())?;
    Some(norm_dynamic(as_path(w.display())))
}

fn check(rule: &NetRule, file: &FileCtx<'_>, u: &UnitCtx<'_>, sink: &mut Sink) {
    let events = &u.facts.events;
    if !events
        .iter()
        .any(|e| matches!(&e.event, Event::Init { pins, .. } if pins.object_format.is_none()))
        || pinned_by_file(file)
        || u.sourced.get().object_format
    {
        return;
    }
    // `rm -rf .git && git init` really creates a repository again
    let removes = u
        .facts
        .regions
        .iter()
        .flat_map(|f| &f.commands)
        .any(|c| program(c).is_some_and(|(p, _)| p == "rm"));
    // Code passes the directory out of band (`cwd=…`), so it is a guess there.
    let code = u8::from(matches!(file.kind, FileKind::Code(_)));

    let mut repos: Vec<Repo> = Vec::new();
    let mut remotes: Vec<Configured> = Vec::new();
    // Best hit per repository: the init is the one cause of all of them.
    let mut best: Vec<(usize, Hit)> = Vec::new();
    for e in events {
        let g = e.git.map(|i| &u.facts.regions[e.region].git_calls[i]);
        match &e.event {
            Event::Init { repo, bare, pins } => {
                let known = repos.iter().any(|r| r.dir.same(repo) == Some(true));
                if known && !removes {
                    continue; // re-init keeps the format
                }
                repos.push(Repo {
                    dir: repo.clone(),
                    raw: init_dir(g),
                    region: e.region,
                    span: e.span.clone(),
                    unpinned: pins.object_format.is_none(),
                    init_bare: *bare,
                });
                continue;
            }
            Event::Clone { repo, .. } => {
                let raw = g.and_then(|g| {
                    let pos = g.positionals(&["-b", "--branch", "--depth", "-o", "-c"]);
                    // `submodule add <url> <path>` has one word more
                    let at = 1 + usize::from(g.sub_text() == Some("submodule"));
                    pos.get(at).map(|w| norm_dynamic(as_path(w.display())))
                });
                repos.push(Repo {
                    dir: repo.clone(),
                    raw,
                    region: e.region,
                    span: e.span.clone(),
                    unpinned: false,
                    init_bare: false,
                });
                continue;
            }
            _ => {}
        }
        let here = match g.and_then(|g| g.globals.git_dir.as_ref()) {
            Some(d) => by_git_dir(&repos, d.display(), &e.cwd).map(|i| (i, false)),
            // `git init "$d"` … `git -C "$d" fetch`: the same words
            None => g
                .and_then(|g| match g.globals.dirs.as_slice() {
                    [d] if d.text.is_none() => Some(norm_dynamic(d.display())),
                    _ => None,
                })
                .and_then(|d| repos.iter().rposition(|r| r.raw.as_ref() == Some(&d)))
                .map(|i| (i, false))
                .or_else(|| seq::repo_of(&repos, |r| &r.dir, &e.cwd)),
        };
        if let Some((name, url)) = configured(e, g) {
            remotes.push((here.map(|(i, _)| i), name, url));
        }
        let (Some((i, maybe)), Some(g)) = (here, g) else {
            continue;
        };
        let repo = &repos[i];
        if !repo.unpinned || g.env_value("GIT_DIR").is_some() {
            continue;
        }
        let Some(word) = network(e, g, rule.direction) else {
            continue;
        };
        let url = remotes
            .iter()
            .rev()
            .find(|(r, n, _)| *n == word && *r == Some(i))
            .map_or(word.as_str(), |(_, _, u)| u.as_str());
        let Remote::Elsewhere(minus) = resolve(url, &e.cwd, i, &repos, u.sourced.get().makes_bare)
        else {
            continue;
        };
        let minus = minus
            + code
            + u8::from(maybe)
            + u8::from(u.facts.regions[e.region].commands[g.command].degraded)
            + u8::from(g.dynamic_exe)
            + u8::from(g.globals.unknown);
        let message = match rule.direction {
            Direction::Fetch => {
                "fetches into a repository made by `git init`, which Git 3.0 creates as SHA-256: \
                 a SHA-1 remote (most hosted repositories) fails with `mismatched algorithms`"
            }
            Direction::Push => {
                "pushes from a repository made by `git init`, which Git 3.0 creates as SHA-256: \
                 a SHA-1 remote (most hosted repositories) rejects it"
            }
        };
        let hit = Hit {
            code: rule.meta.code,
            at: At::Region {
                region: e.region,
                span: g.span.clone(),
            },
            message: message.to_string(),
            minus,
            fix: None,
            related: vec![(
                At::Region {
                    region: repo.region,
                    span: repo.span.clone(),
                },
                "the repository is created here without a pinned object format".to_string(),
            )],
            severity: None,
        };
        match best.iter_mut().find(|(r, _)| *r == i) {
            Some((_, old)) if hit.minus < old.minus => *old = hit,
            Some(_) => {}
            None => best.push((i, hit)),
        }
    }
    for (_, hit) in best {
        sink.push(hit);
    }
}

const PIN: FixTemplate = FixTemplate {
    id: "pin",
    text: "if the remote is SHA-1, pin the format: `git -c init.defaultObjectFormat=sha1 init` (portable; an exported `GIT_DEFAULT_HASH` wins over it)",
    replacement: None,
    min_git: ALL_GIT,
};
const PIN_FLAG: FixTemplate = FixTemplate {
    id: "pin-flag",
    text: "if the remote is SHA-1, pin the format: `git init --object-format=sha1` (wins over any environment)",
    replacement: None,
    min_git: GitVersion::new(2, 27, 0),
};

pub(super) static G3701: NetRule = NetRule {
    direction: Direction::Fetch,
    meta: RuleMeta {
        code: "G3701",
        slug: "init-then-fetch-hash-mismatch",
        title: "fetch into a fresh `git init` without a pinned object format",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::SHA256,
        explain: "`git init` creates a SHA-256 repository, and fetching from a SHA-1 remote stops with `fatal: mismatched algorithms: client sha256; server sha1`. Most existing repositories are SHA-1. `git clone` is safe, because it adopts the format of the remote.\n\n\
                  Remotes created in the same script or job are not reported. The confidence is medium when the remote is not clearly a URL. There is one finding per `git init`.",
        fixes: &[
            FixTemplate {
                id: "clone",
                text: "clone instead, which adopts the remote's format: `git clone [--depth 1] [--branch X] URL dir`",
                replacement: None,
                min_git: ALL_GIT,
            },
            PIN_FLAG,
            PIN,
            FixTemplate {
                id: "detect",
                text: "ask the remote: `fmt=$(git ls-remote --show-object-format \"$URL\" | sed -n 's/^object-format: //p')`, then `git init --object-format=\"$fmt\"`",
                replacement: None,
                min_git: GitVersion::new(2, 98, 0),
            },
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - run: |\n          git init --bare .\n          git remote add origin \"$GITHUB_SERVER_URL/$GITHUB_REPOSITORY\"\n          git fetch -- origin \"$GITHUB_REF\"\n",
            ),
            Example::fires(
                "install.sh",
                "git init \"${DIR}\"\ngit --git-dir=\"${DIR}/.git\" remote add origin \"$(source_url)\"\ngit --git-dir=\"$DIR\"/.git --work-tree=\"$DIR\" fetch origin tag v1 --depth=1\n",
            ),
            Example::fires(
                "a.ps1",
                "git init src\nSet-Location src\ngit remote add origin $Url\ngit fetch --depth 1 origin $Sha\n",
            ),
            Example::fires(
                "Makefile",
                "src:\n\tgit init $@\n\tcd $@ && git fetch --depth 1 $(URL) $(REV)\n",
            ),
            Example::silent(
                "a.sh",
                "git init lib\ngit init app\ncd app\ngit submodule add ../lib sub\ncd sub\ngit fetch\n",
            ),
            Example::fires(
                "ci.sh",
                "git init src && cd src && git remote add origin \"$URL\" && git fetch --depth 1 origin \"$SHA\"\n",
            ),
            Example::fires(
                "a.sh",
                "git init r\ngit -C r pull https://github.com/o/r.git main\n",
            ),
            Example::fires(
                "a.sh",
                "mkdir w && cd w\ngit init\ngit remote add -f up git@github.com:o/r.git\n",
            ),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          git init .\n          git remote add origin https://github.com/${{ github.repository }}\n          git fetch --depth 1 origin ${{ github.sha }}\n          git checkout FETCH_HEAD\n",
            ),
            Example::fires(
                "Dockerfile",
                "FROM alpine\nRUN git init /src && cd /src && git fetch --depth 1 https://github.com/o/r \"$REV\"\n",
            ),
            Example::silent(
                "a.sh",
                "git init --object-format=sha1 r && cd r && git fetch https://github.com/o/r\n",
            ),
            Example::silent(
                "a.sh",
                "git -c init.defaultObjectFormat=sha1 init r\ngit -C r fetch \"$URL\"\n",
            ),
            Example::silent(
                "a.sh",
                "export GIT_DEFAULT_HASH=sha1\ngit init r && git -C r fetch \"$URL\"\n",
            ),
            Example::silent(
                "a.sh",
                "git config --global init.defaultObjectFormat sha1\ngit init r && git -C r fetch \"$URL\"\n",
            ),
            Example::silent(
                "a.sh",
                "git init up\ngit init r && cd r && git remote add origin ../up && git fetch origin\n",
            ),
            Example::silent(
                "a.sh",
                "git init --bare \"$TMP/srv.git\"\ngit init r && cd r && git remote add origin \"file://$TMP/srv.git\" && git fetch origin\n",
            ),
            Example::silent("a.sh", "git clone \"$URL\" r && cd r && git fetch origin\n"),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\nenv:\n  GIT_DEFAULT_HASH: sha1\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: git init . && git fetch https://github.com/o/r\n",
            ),
            Example::silent(
                "a.ps1",
                "$env:GIT_DEFAULT_HASH = 'sha1'\ngit init src\ngit -C src fetch $Url\n",
            ),
            Example::silent(
                "Makefile",
                "export GIT_DEFAULT_HASH = sha1\nsrc:\n\tgit init $@ && cd $@ && git fetch $(URL)\n",
            ),
        ],
    },
};

pub(super) static G3702: NetRule = NetRule {
    direction: Direction::Push,
    meta: RuleMeta {
        code: "G3702",
        slug: "init-then-push-hash-mismatch",
        title: "push from a fresh `git init` without a pinned object format",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::SHA256,
        explain: "`git init` creates a SHA-256 repository, and pushing to a SHA-1 remote stops with `fatal: the receiving end does not support this repository's hash algorithm`. Scripts that deploy to a pages branch from a fresh repository are the usual case.\n\n\
                  Remotes created in the same script or job are not reported. The confidence is medium when the remote is not clearly a URL. There is one finding per `git init`.",
        fixes: &[
            PIN_FLAG,
            PIN,
            FixTemplate {
                id: "clone",
                text: "clone the target branch and commit into it: `git clone --branch gh-pages URL dir`",
                replacement: None,
                min_git: ALL_GIT,
            },
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                "deploy.sh",
                "cd dist && git init && git add -A && git commit -m deploy && git push -f \"$REMOTE\" HEAD:gh-pages\n",
            ),
            Example::fires(
                "a.sh",
                "git init site\ncd site\ngit commit --allow-empty -m x\ngit remote add origin git@github.com:o/r.git\ngit push -u origin HEAD\n",
            ),
            Example::fires(
                ".github/workflows/pages.yml",
                "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          cd public\n          git init\n          git add -A && git commit -m deploy\n          git push --force https://x:${{ secrets.T }}@github.com/o/r.git HEAD:gh-pages\n",
            ),
            Example::fires(
                "a.ps1",
                "Push-Location dist\ngit init\ngit add -A\ngit commit -m deploy\ngit push -f $Remote HEAD:gh-pages\n",
            ),
            Example::fires(
                "Makefile",
                "deploy:\n\tcd dist && git init && git add -A && git commit -m x && git push -f $(REMOTE) HEAD:gh-pages\n",
            ),
            Example::silent(
                "a.sh",
                "git init --object-format=sha1 site && cd site && git push -f \"$REMOTE\" HEAD:gh-pages\n",
            ),
            Example::silent(
                "a.sh",
                "git init --bare srv.git\ngit init w && cd w && git commit --allow-empty -m x && git push ../srv.git HEAD:main\n",
            ),
            Example::silent(
                "a.sh",
                "git clone --branch gh-pages \"$REMOTE\" site && cd site && git push origin gh-pages\n",
            ),
            Example::silent("a.sh", "git push origin HEAD\n"),
            Example::silent(
                "a.sh",
                "git init fixture\ncd app && git push https://github.com/o/r HEAD\n",
            ),
            Example::silent(
                "a.ps1",
                "git init --object-format=sha1 site\ngit -C site push $Remote HEAD\n",
            ),
        ],
    },
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Finding;

    fn found(path: &str, text: &str, code: &str) -> Vec<Finding> {
        let mut f = crate::engine::scan_text(path, text);
        f.retain(|f| f.code == code);
        f
    }

    #[test]
    fn remote_spellings() {
        for u in ["https://h/r", "ssh://h/r", "git@h:o/r", "host:o/r.git"] {
            assert!(is_url(u), "{u}");
        }
        for u in ["origin", "../r", "file:///r", "$X", "C:/r"] {
            assert!(!is_url(u), "{u}");
        }
        for u in ["$URL", "${REPO_URL}", "$REMOTE", "$repo"] {
            assert!(url_variable(u), "{u}");
        }
        for u in ["$1", "$SRC", "$REPO_DIR", "$repo/x", "origin"] {
            assert!(!url_variable(u), "{u}");
        }
        assert_eq!(as_path("file://$PWD/r"), "r");
        assert_eq!(norm_dynamic("${T}/r/"), norm_dynamic("\"$T\"/r"));
    }

    #[test]
    fn finding_points_at_the_fetch_and_the_init() {
        let f = found(
            "a.sh",
            "git init r\ncd r\ngit remote add origin https://h/r\ngit fetch origin\ngit fetch origin x\n",
            "G3701",
        );
        assert_eq!(f.len(), 1, "one per repository");
        assert_eq!((f[0].start.line, f[0].related[0].start.line), (4, 1));
        assert_eq!(f[0].confidence, Confidence::High);
        assert_eq!(f[0].fix.map(|x| x.id), Some("clone"));
    }

    #[test]
    fn confidence_follows_the_remote_and_the_directory() {
        let conf = |t: &str| found("a.sh", t, "G3701")[0].confidence;
        assert_eq!(conf("git init r\ngit -C r fetch $1\n"), Confidence::Medium);
        assert_eq!(
            conf("git init r\ngit -C r fetch ../o\n"),
            Confidence::Medium
        );
        assert_eq!(
            conf("git init r\ncd \"$X\"\ngit fetch https://h/r\n"),
            Confidence::Medium
        );
        // the clearest of several fetches is reported
        assert_eq!(
            conf("git init r\ncd r\ngit fetch $1\ngit fetch https://h/r\n"),
            Confidence::High
        );
        let py = "run(['git', 'init'], cwd=a)\nrun(['git', 'push', 'https://h/r', 'HEAD:x'])\n";
        assert_eq!(found("a.py", py, "G3702")[0].confidence, Confidence::Medium);
    }

    #[test]
    fn remotes_from_config_and_set_url() {
        for set in [
            "git config remote.origin.url https://h/r",
            "git remote set-url origin https://h/r",
        ] {
            let f = found(
                "a.sh",
                &format!("git init r\ncd r\n{set}\ngit push origin HEAD\n"),
                "G3702",
            );
            assert_eq!(f[0].confidence, Confidence::High, "{set}");
        }
    }

    #[test]
    fn reinit_of_a_clone_keeps_its_format() {
        let t = "git clone https://h/r r\ncd r\ngit init\ngit fetch origin\n";
        assert!(found("a.sh", t, "G3701").is_empty());
        let t =
            "git clone https://h/r r\ncd r\nrm -rf .git\ngit init\ngit push https://h/r HEAD:x\n";
        assert_eq!(found("a.sh", t, "G3702").len(), 1);
    }

    #[test]
    fn dockerfile_env_pins() {
        let t = "FROM a\nENV GIT_DEFAULT_HASH=sha1\nRUN git init r && git -C r fetch https://h/r\n";
        assert!(found("Dockerfile", t, "G3701").is_empty());
        let t = "FROM a\nRUN git init r && git -C r fetch https://h/r\n";
        assert_eq!(found("Dockerfile", t, "G3701").len(), 1);
    }
}
