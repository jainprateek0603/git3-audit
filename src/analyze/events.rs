//! Unit events and pins for sequence rules (arch §6.3, G3301/G3701/G3702).
//!
//! Walks a unit's commands in order with a symbolic cwd per subshell scope.
//! `cd`/`pushd` move it; `( … )`, `$( … )` and `sh -c` scope it; `git -C`
//! overrides it per call. A region with `new_session` starts a fresh shell
//! (cwd and exported env reset); global/system git config set earlier stays,
//! since the filesystem persists.

use std::collections::HashMap;

use super::{CommandCall, Facts, GitCall, Span, Word};
use crate::extract::Unit;

/// Symbolic working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cwd {
    /// Relative to where the unit's shell started (`""` = that dir), or
    /// absolute (`/srv/x`).
    Known(String),
    Unknown,
}

impl Cwd {
    pub fn start() -> Cwd {
        Cwd::Known(String::new())
    }

    /// `cd p` from here.
    pub fn join(&self, p: &Word) -> Cwd {
        let Some(t) = p.text.as_deref() else {
            return Cwd::Unknown;
        };
        self.join_str(t)
    }

    pub fn join_str(&self, t: &str) -> Cwd {
        if t.is_empty() || t.starts_with('~') || t == "-" {
            return Cwd::Unknown;
        }
        let abs = t.starts_with('/') || t.starts_with('\\') || t.get(1..2) == Some(":");
        let base = match (abs, self) {
            (true, _) => String::from(if t.starts_with('/') { "/" } else { "" }),
            (false, Cwd::Known(b)) => b.clone(),
            (false, Cwd::Unknown) => return Cwd::Unknown,
        };
        let mut parts: Vec<String> = base
            .split('/')
            .filter(|c| !c.is_empty())
            .map(String::from)
            .collect();
        for c in t.split(['/', '\\']).filter(|c| !c.is_empty() && *c != ".") {
            if c == ".." && parts.last().is_some_and(|l| l != "..") {
                parts.pop();
            } else if !(c.len() == 2 && c.ends_with(':') && abs) {
                parts.push(c.to_string());
            }
        }
        let joined = parts.join("/");
        Cwd::Known(if base.starts_with('/') {
            format!("/{joined}")
        } else {
            joined
        })
    }

    /// `self` is `repo` or below it: `Some(true/false)` when both are
    /// known; `None` = maybe. The start dir `""` holds every relative path.
    pub fn inside(&self, repo: &Cwd) -> Option<bool> {
        let (Cwd::Known(d), Cwd::Known(r)) = (self, repo) else {
            return None;
        };
        Some(if r.is_empty() {
            !d.starts_with('/') && !d.starts_with("..") && !d.contains(':')
        } else {
            d == r
                || d.strip_prefix(r.as_str())
                    .is_some_and(|rest| rest.starts_with('/') || r.ends_with('/'))
        })
    }

    /// `Some(true/false)` when both are known; `None` = maybe.
    pub fn same(&self, other: &Cwd) -> Option<bool> {
        match (self, other) {
            (Cwd::Known(a), Cwd::Known(b)) => Some(a == b),
            _ => None,
        }
    }
}

/// Settings that decide what a new repository looks like.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pins {
    /// `--object-format`, `-c init.defaultObjectFormat`, `GIT_DEFAULT_HASH`, or
    /// earlier global config. Dynamic values keep their raw text.
    pub object_format: Option<String>,
    /// Both name generations (`--ref-format`/`--ref-storage-format`, …).
    pub ref_format: Option<String>,
    /// `-b`/`--initial-branch`, `-c init.defaultBranch`, earlier config.
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigScope {
    Local,
    Global,
    System,
    Worktree,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `git init [dir]`. `repo`: the new repository's directory.
    Init {
        repo: Cwd,
        bare: bool,
        pins: Pins,
    },
    Clone {
        url: Option<String>,
        repo: Cwd,
        bare: bool,
        mirror: bool,
        pins: Pins,
    },
    RemoteAdd {
        name: Option<String>,
        url: Option<String>,
    },
    Fetch {
        remote: Option<String>,
        refspecs: Vec<String>,
    },
    Pull {
        remote: Option<String>,
        refspecs: Vec<String>,
    },
    Push {
        remote: Option<String>,
        refspecs: Vec<String>,
    },
    /// `checkout -b`, `switch -c`, `branch x`, `branch -m x`: legitimises a name.
    BranchCreate {
        name: Option<String>,
    },
    Cd {
        to: Cwd,
    },
    ConfigSet {
        key: Option<String>,
        value: Option<String>,
        scope: ConfigScope,
    },
    /// `export K=v`.
    EnvSet {
        key: String,
        value: Option<String>,
    },
    /// Any other git call (`log`, `rev-parse`, `config --get`, …); rules
    /// read it through [`EventAt::git`].
    Git,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventAt {
    /// Region index within the unit.
    pub region: usize,
    pub span: Span,
    /// Effective directory of the command (cwd plus `git -C`).
    pub cwd: Cwd,
    pub degraded: bool,
    pub event: Event,
    /// Index of the `GitCall` in the region's facts, for events from git.
    pub git: Option<usize>,
}

const OBJECT_FORMAT_KEYS: &[&str] = &["init.defaultobjectformat"];
const REF_FORMAT_KEYS: &[&str] = &["init.defaultrefformat", "init.defaultrefstorageformat"];
const BRANCH_KEYS: &[&str] = &["init.defaultbranch"];
const HASH_ENV: &[&str] = &["GIT_DEFAULT_HASH"];
const REF_ENV: &[&str] = &["GIT_DEFAULT_REF_FORMAT", "GIT_DEFAULT_REF_STORAGE_FORMAT"];

#[derive(Default)]
struct State {
    top: Option<Cwd>,
    scoped: HashMap<u32, Cwd>,
    env: HashMap<String, Option<String>>,
    /// Global/system config set earlier in the unit (normalised key → value).
    config: HashMap<String, Option<String>>,
}

impl State {
    fn cwd(&mut self, scopes: &[u32]) -> Cwd {
        let mut cur = self.top.clone().unwrap_or_else(Cwd::start);
        for s in scopes {
            cur = self.scoped.entry(*s).or_insert(cur).clone();
        }
        cur
    }
    fn set_cwd(&mut self, scopes: &[u32], c: Cwd) {
        match scopes.last() {
            Some(s) => {
                self.scoped.insert(*s, c);
            }
            None => self.top = Some(c),
        }
    }
}

fn shown(w: &Word) -> String {
    w.display().to_string()
}

pub fn unit_events(unit: &Unit, facts: &[Facts]) -> Vec<EventAt> {
    let mut st = State::default();
    let mut out = Vec::new();
    for (ri, (region, f)) in unit.regions.iter().zip(facts).enumerate() {
        if region.new_session {
            st.top = None;
            st.scoped.clear();
            st.env.clear();
        }
        let degraded_region = region.degraded || region.approx;
        let mut git_by_cmd: HashMap<usize, (usize, &GitCall)> = HashMap::new();
        for (gi, g) in f.git_calls.iter().enumerate() {
            git_by_cmd.insert(g.command, (gi, g));
        }
        for (ci, c) in f.commands.iter().enumerate() {
            let cwd = st.cwd(&c.scopes);
            if let Some(&(gi, g)) = git_by_cmd.get(&ci) {
                let mut dir = cwd.clone();
                for d in &g.globals.dirs {
                    dir = dir.join(d);
                }
                let e = git_event(g, &dir, &st).unwrap_or(Event::Git);
                if let Event::ConfigSet {
                    key: Some(k),
                    value,
                    scope: ConfigScope::Global | ConfigScope::System,
                } = &e
                {
                    st.config.insert(k.clone(), value.clone());
                }
                out.push(EventAt {
                    region: ri,
                    span: g.span.clone(),
                    cwd: dir,
                    degraded: g.degraded || degraded_region,
                    event: e,
                    git: Some(gi),
                });
                continue;
            }
            let mut emit = |cwd: Cwd, span: Span, degraded: bool, event: Event| {
                out.push(EventAt {
                    region: ri,
                    span,
                    cwd,
                    degraded: degraded || degraded_region,
                    event,
                    git: None,
                });
            };
            shell_event(c, cwd, &mut st, &mut emit);
        }
    }
    out
}

fn shell_event(
    c: &CommandCall,
    cwd: Cwd,
    st: &mut State,
    emit: &mut impl FnMut(Cwd, Span, bool, Event),
) {
    if c.declaration {
        if c.argv.first().is_some_and(|w| w.is("export")) {
            for (k, v) in &c.env {
                st.env.insert(k.clone(), v.text.is_some().then(|| shown(v)));
                emit(
                    cwd.clone(),
                    c.span.clone(),
                    c.degraded,
                    Event::EnvSet {
                        key: k.clone(),
                        value: v.text.clone(),
                    },
                );
            }
        }
        return;
    }
    let Some(name) = c.argv.first().and_then(|w| w.text.as_deref()) else {
        return;
    };
    let to = match name {
        "cd" | "pushd" => {
            let args: Vec<&Word> = c.argv[1..]
                .iter()
                .filter(|w| {
                    !w.text
                        .as_deref()
                        .is_some_and(|t| t.starts_with('-') && t.len() > 1)
                })
                .collect();
            match args.first() {
                Some(w) => cwd.join(w),
                None => Cwd::Unknown, // `cd` alone: $HOME
            }
        }
        "popd" => Cwd::Unknown,
        _ => return,
    };
    st.set_cwd(&c.scopes, to.clone());
    emit(to.clone(), c.span.clone(), c.degraded, Event::Cd { to });
}

fn texts(ws: &[&Word]) -> Vec<String> {
    ws.iter().map(|w| shown(w)).collect()
}

/// First of: call option, `-c` key, env prefix, exported env, earlier config.
fn pin(g: &GitCall, st: &State, opts: &[&str], keys: &[&str], envs: &[&str]) -> Option<String> {
    let dynamic = |v: Option<&str>| v.map_or_else(|| "<dynamic>".to_string(), String::from);
    if !opts.is_empty()
        && let Some(v) = g.opt_value(opts)
    {
        return Some(dynamic(v));
    }
    for e in envs {
        if let Some(v) = g.env_value(e) {
            return Some(dynamic(v));
        }
        if let Some(v) = st.env.get(*e) {
            return Some(dynamic(v.as_deref()));
        }
    }
    for k in keys {
        if let Some(v) = g.config(k) {
            return Some(dynamic(v));
        }
    }
    keys.iter()
        .find_map(|k| st.config.get(*k))
        .map(|v| dynamic(v.as_deref()))
}

const INIT_VALUE_OPTS: &[&str] = &[
    "-b",
    "--initial-branch",
    "--template",
    "--separate-git-dir",
    "--object-format",
    "--ref-format",
    "--ref-storage-format",
];
const CLONE_VALUE_OPTS: &[&str] = &[
    "-b",
    "--branch",
    "-o",
    "--origin",
    "--depth",
    "--reference",
    "--reference-if-able",
    "--template",
    "-c",
    "--config",
    "-u",
    "--upload-pack",
    "--separate-git-dir",
    "--filter",
    "-j",
    "--jobs",
    "--ref-format",
    "--bundle-uri",
    "--server-option",
    "--shallow-since",
    "--shallow-exclude",
    "--revision",
];
const FETCH_VALUE_OPTS: &[&str] = &[
    "--depth",
    "--deepen",
    "--shallow-since",
    "--shallow-exclude",
    "-j",
    "--jobs",
    "--refmap",
    "-o",
    "--server-option",
    "--upload-pack",
    "--negotiation-tip",
    "--filter",
    "-s",
    "--strategy",
    "-X",
    "--strategy-option",
    "--recurse-submodules-default",
];
const PUSH_VALUE_OPTS: &[&str] = &["-o", "--push-option", "--repo", "--receive-pack", "--exec"];

fn git_event(g: &GitCall, dir: &Cwd, st: &State) -> Option<Event> {
    let sub = g.sub_text()?;
    Some(match sub {
        "init" => {
            let pos = g.positionals(INIT_VALUE_OPTS);
            let repo = pos.first().map_or_else(|| dir.clone(), |w| dir.join(w));
            Event::Init {
                repo,
                bare: g.globals.bare || g.has_flag(&["--bare"]),
                pins: Pins {
                    object_format: pin(g, st, &["--object-format"], OBJECT_FORMAT_KEYS, HASH_ENV),
                    ref_format: pin(
                        g,
                        st,
                        &["--ref-format", "--ref-storage-format"],
                        REF_FORMAT_KEYS,
                        REF_ENV,
                    ),
                    branch: pin(g, st, &["-b", "--initial-branch"], BRANCH_KEYS, &[]),
                },
            }
        }
        "clone" => {
            let pos = g.positionals(CLONE_VALUE_OPTS);
            let url = pos.first().map(|w| shown(w));
            let bare = g.has_flag(&["--bare"]);
            let mirror = g.has_flag(&["--mirror"]);
            let repo = match (pos.get(1), &url) {
                (Some(d), _) => dir.join(d),
                (None, Some(u)) if !u.contains('$') => {
                    let base = u
                        .trim_end_matches('/')
                        .rsplit(['/', ':'])
                        .next()
                        .unwrap_or(u);
                    let base = base.trim_end_matches(".git");
                    let name = if bare || mirror {
                        format!("{base}.git")
                    } else {
                        base.to_string()
                    };
                    dir.join_str(&name)
                }
                _ => Cwd::Unknown,
            };
            Event::Clone {
                url,
                repo,
                bare,
                mirror,
                pins: Pins {
                    object_format: None,
                    ref_format: pin(g, st, &["--ref-format"], REF_FORMAT_KEYS, REF_ENV),
                    branch: None,
                },
            }
        }
        // A clone inside the work tree: commands there run in the submodule.
        "submodule" => {
            let pos = g.positionals(&["-b", "--branch", "--name", "--reference", "--depth"]);
            if !pos.first().is_some_and(|w| w.is("add")) {
                return None;
            }
            let url = shown(pos.get(1)?);
            let repo = match pos.get(2) {
                Some(d) => dir.join(d),
                None if url.contains('$') => return None,
                None => {
                    let base = url.trim_end_matches('/').rsplit(['/', ':']).next()?;
                    dir.join_str(base.trim_end_matches(".git"))
                }
            };
            Event::Clone {
                url: Some(url),
                repo,
                bare: false,
                mirror: false,
                pins: Pins::default(),
            }
        }
        "remote" => {
            let pos = g.positionals(&["-t", "-m"]);
            if !pos.first().is_some_and(|w| w.is("add")) {
                return None;
            }
            Event::RemoteAdd {
                name: pos.get(1).map(|w| shown(w)),
                url: pos.get(2).map(|w| shown(w)),
            }
        }
        "fetch" | "pull" | "push" => {
            let opts = if sub == "push" {
                PUSH_VALUE_OPTS
            } else {
                FETCH_VALUE_OPTS
            };
            let pos = g.positionals(opts);
            let remote = pos.first().map(|w| shown(w));
            let refspecs = texts(&pos.iter().skip(1).copied().collect::<Vec<_>>());
            match sub {
                "fetch" => Event::Fetch { remote, refspecs },
                "pull" => Event::Pull { remote, refspecs },
                _ => Event::Push { remote, refspecs },
            }
        }
        "checkout" | "switch" => {
            let flags: &[&str] = if sub == "checkout" {
                &["-b", "-B"]
            } else {
                &["-c", "-C", "--create", "--force-create"]
            };
            let name = g.opt_value(flags)?;
            Event::BranchCreate {
                name: name.map(String::from),
            }
        }
        "branch" => {
            let listing = g.has_flag(&[
                "-d",
                "-D",
                "--delete",
                "-l",
                "--list",
                "-a",
                "-r",
                "--all",
                "--remotes",
                "--show-current",
                "--contains",
                "--no-contains",
                "--merged",
                "--no-merged",
                "-u",
                "--set-upstream-to",
                "--unset-upstream",
                "--edit-description",
                "-v",
                "-vv",
            ]);
            if listing {
                return None;
            }
            let pos = g.positionals(&["-t", "--track", "--format", "--sort"]);
            let renaming = g.has_flag(&["-m", "-M", "--move", "-c", "-C", "--copy"]);
            let name = if renaming { pos.last() } else { pos.first() }?;
            Event::BranchCreate {
                name: name.text.clone(),
            }
        }
        "config" => {
            let reading = g.has_flag(&[
                "--get",
                "--get-all",
                "--get-regexp",
                "--unset",
                "--unset-all",
                "-l",
                "--list",
                "--remove-section",
                "--rename-section",
                "-e",
                "--edit",
                "--get-urlmatch",
            ]);
            let mut pos = g.positionals(&[
                "-f",
                "--file",
                "--blob",
                "--type",
                "--default",
                "--comment",
                "--value",
            ]);
            if let Some(first) = pos.first().and_then(|w| w.text.as_deref()) {
                match first {
                    "set" => {
                        pos.remove(0);
                    }
                    "get" | "list" | "unset" | "edit" | "rename-section" | "remove-section" => {
                        return None;
                    }
                    _ => {}
                }
            }
            if reading || pos.len() < 2 {
                return None;
            }
            let scope = if g.has_flag(&["--global"]) {
                ConfigScope::Global
            } else if g.has_flag(&["--system"]) {
                ConfigScope::System
            } else if g.has_flag(&["--worktree"]) {
                ConfigScope::Worktree
            } else if g.opt_value(&["-f", "--file"]).is_some() {
                ConfigScope::File
            } else {
                ConfigScope::Local
            };
            Event::ConfigSet {
                key: pos[0].text.as_deref().map(super::git::norm_key),
                value: pos[1].text.clone(),
                scope,
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::analyze_unit;
    use crate::extract::{Lang, Region, SpanMap};

    fn unit(scripts: &[(&str, bool)]) -> Unit {
        Unit {
            name: "u".into(),
            regions: scripts
                .iter()
                .map(|(t, new)| Region {
                    lang: Lang::Sh,
                    text: (*t).into(),
                    map: SpanMap::identity(0),
                    origin: String::new(),
                    approx: false,
                    degraded: false,
                    new_session: *new,
                })
                .collect(),
        }
    }

    fn events(scripts: &[(&str, bool)]) -> Vec<EventAt> {
        analyze_unit(&unit(scripts)).events
    }

    #[test]
    fn worked_example_g3301() {
        let ev = events(&[(
            "git init site && cd site && echo hi > x && git push origin master\n",
            true,
        )]);
        let init = &ev[0];
        assert_eq!(
            init.event,
            Event::Init {
                repo: Cwd::Known("site".into()),
                bare: false,
                pins: Pins::default()
            }
        );
        let push = ev
            .iter()
            .find(|e| matches!(e.event, Event::Push { .. }))
            .unwrap();
        assert_eq!(push.cwd, Cwd::Known("site".into()));
        assert_eq!(
            push.event,
            Event::Push {
                remote: Some("origin".into()),
                refspecs: vec!["master".into()]
            }
        );
    }

    #[test]
    fn pins_from_every_spelling() {
        let ev = events(&[(
            "git config --global init.defaultBranch main\n\
             export GIT_DEFAULT_HASH=sha1\n\
             git -c init.defaultRefFormat=files init a\n\
             GIT_DEFAULT_REF_STORAGE_FORMAT=files git init --object-format=sha256 -b trunk b\n",
            true,
        )]);
        let inits: Vec<&Pins> = ev
            .iter()
            .filter_map(|e| match &e.event {
                Event::Init { pins, .. } => Some(pins),
                _ => None,
            })
            .collect();
        assert_eq!(
            inits[0].branch.as_deref(),
            Some("main"),
            "earlier global config"
        );
        assert_eq!(
            inits[0].object_format.as_deref(),
            Some("sha1"),
            "exported env"
        );
        assert_eq!(inits[0].ref_format.as_deref(), Some("files"));
        assert_eq!(
            inits[1].object_format.as_deref(),
            Some("sha256"),
            "flag wins"
        );
        assert_eq!(
            inits[1].ref_format.as_deref(),
            Some("files"),
            "new env name"
        );
        assert_eq!(inits[1].branch.as_deref(), Some("trunk"));
    }

    #[test]
    fn cwd_scopes_sessions_and_dash_c() {
        let ev = events(&[
            (
                "cd work\n(cd sub && git init)\ngit -C ../other init x\n",
                true,
            ),
            ("git init y\n", true),
            ("git init z\n", false),
        ]);
        let repos: Vec<Cwd> = ev
            .iter()
            .filter_map(|e| match &e.event {
                Event::Init { repo, .. } => Some(repo.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            repos,
            [
                Cwd::Known("work/sub".into()),
                Cwd::Known("other/x".into()),
                Cwd::Known("y".into()),
                Cwd::Known("z".into()),
            ]
        );
        let ev = events(&[("cd \"$DIR\"\ngit init\n", true)]);
        assert!(matches!(
            &ev[1].event,
            Event::Init {
                repo: Cwd::Unknown,
                ..
            }
        ));
    }

    #[test]
    fn clone_remote_branch_config_events() {
        let ev = events(&[(
            "git clone --bare https://example.com/r.git\n\
             git clone -b dev git@host:org/app.git src\n\
             git remote add up ../up.git\n\
             git checkout -b master\n\
             git branch -m main\n\
             git branch -d old\n\
             git config user.name x\n\
             git config --get user.name\n\
             git fetch --depth 1 origin main\n",
            true,
        )]);
        let kinds: Vec<String> = ev
            .iter()
            .filter(|e| e.event != Event::Git)
            .map(|e| format!("{:?}", e.event))
            .collect();
        assert!(
            kinds[0].contains("repo: Known(\"r.git\"), bare: true"),
            "{}",
            kinds[0]
        );
        assert!(kinds[1].contains("repo: Known(\"src\")"), "{}", kinds[1]);
        assert!(kinds[2].contains("RemoteAdd { name: Some(\"up\")"));
        assert_eq!(kinds[3], "BranchCreate { name: Some(\"master\") }");
        assert_eq!(kinds[4], "BranchCreate { name: Some(\"main\") }");
        assert!(kinds[5].starts_with("ConfigSet { key: Some(\"user.name\")"));
        assert_eq!(
            kinds[6],
            "Fetch { remote: Some(\"origin\"), refspecs: [\"main\"] }"
        );
        assert_eq!(kinds.len(), 7);
        assert_eq!(
            ev.len(),
            9,
            "branch -d and config --get are plain git events"
        );
        assert!(ev.iter().all(|e| e.git.is_some()));
    }

    #[test]
    fn cwd_join() {
        let c = Cwd::start();
        assert_eq!(c.join_str("a/./b/../c"), Cwd::Known("a/c".into()));
        assert_eq!(c.join_str("../x"), Cwd::Known("../x".into()));
        assert_eq!(c.join_str("/srv/app"), Cwd::Known("/srv/app".into()));
        assert_eq!(
            Cwd::Known("/srv".into()).join_str("app"),
            Cwd::Known("/srv/app".into())
        );
        assert_eq!(c.join_str("~/x"), Cwd::Unknown);
        assert_eq!(Cwd::Unknown.same(&c), None);
        let k = |s: &str| Cwd::Known(s.into());
        assert_eq!(k("site/sub").inside(&k("site")), Some(true));
        assert_eq!(k("sites").inside(&k("site")), Some(false));
        assert_eq!(k("a").inside(&c), Some(true));
        assert_eq!(k("/tmp").inside(&c), Some(false));
        assert_eq!(k("a").inside(&Cwd::Unknown), None);
    }
}
