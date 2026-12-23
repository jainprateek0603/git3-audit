//! G35xx: building Git from source. Since 2.55 Git's build needs a Rust
//! toolchain unless it is opted out of, and 3.0 removes the opt-out.
//!
//! Three facts have to meet in one unit (a Dockerfile stage, a script, a CI
//! job): Git source is obtained, it is built, and nothing hints at Rust.
//! The first two come from commands; Rust, opt-outs and versions are looked up
//! in the text, because `ENV`, `ARG`, `COPY --from=rust` and `uses:` are not
//! shell. The Rust test is generous: any mention silences the rule.

use std::ops::Range;

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FileCtx, FixTemplate, Hit, Premise,
    PremiseStatus, Rule, RuleMeta, Severity, Sink, UnitCtx, change,
};
use crate::analyze::{CommandCall, Cwd, Event, GitCall, Word, program};
use crate::classify::FileKind;
use crate::version::GitVersion;

/// First release whose default build needs Rust.
const NEEDS_RUST: GitVersion = GitVersion::new(2, 55, 0);

pub(super) struct BuildRule {
    meta: RuleMeta,
}

impl Rule for BuildRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn check_unit(&self, file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink) {
        check(self.meta.code, file, unit, sink);
    }
}

/// Which Git a source is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Version {
    Static(GitVersion),
    /// Text with a variable (`${GIT_VERSION}`), looked up in the file.
    Dynamic(String),
    /// Default branch, or nothing to read it from.
    Unknown,
}

/// `v2.43.0`, `2.43`, `2.43.0.tar.gz`; also with variables.
fn version_of(t: &str) -> Version {
    let t = t.trim_start_matches("refs/tags/");
    if t.contains('$') {
        return Version::Dynamic(t.to_string());
    }
    let t = t.strip_prefix('v').unwrap_or(t);
    let end = t
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(t.len());
    t[..end]
        .trim_end_matches('.')
        .parse()
        .map_or(Version::Unknown, Version::Static)
}

/// `https://github.com/git/git(.git)`, kernel.org's `pub/scm/git/git.git`.
fn is_git_repo(url: &str) -> bool {
    let u = url.trim_end_matches('/').trim_end_matches(".git");
    let u = u.to_ascii_lowercase();
    ["github.com", "kernel.org", "googlesource.com", "gitlab.com"]
        .iter()
        .any(|h| u.contains(h))
        && [
            "/git/git",
            ":git/git",
            "/git-for-windows/git",
            "/git-vcs/git",
        ]
        .iter()
        .any(|s| u.ends_with(s))
}

/// Git's version when `t` names a Git source archive: a `git-<ver>.tar.*`
/// release or a GitHub archive of `git/git`.
fn archive(t: &str) -> Option<Version> {
    let ext = [".tar.gz", ".tar.xz", ".tar.bz2", ".tgz", ".zip"];
    let base = t.rsplit('/').next().unwrap_or(t);
    let stem = ext.iter().find_map(|e| base.strip_suffix(e));
    if let Some((_, rest)) = t.split_once("github.com/git/git/") {
        let known = ["archive/", "tarball/", "tar.gz/", "zipball/", "zip/"];
        return known
            .iter()
            .any(|k| rest.starts_with(k))
            .then(|| version_of(stem.unwrap_or(base)));
    }
    let v = stem?.strip_prefix("git-")?;
    // not `git-lfs-3.4.tar.gz`, `git-cinnabar-…`
    let starts = v.strip_prefix('v').unwrap_or(v);
    starts
        .starts_with(|c: char| c.is_ascii_digit() || c == '$')
        .then(|| version_of(v))
}

/// Version a variable text resolves to, from `NAME=2.43.0`, `ENV NAME 2.43.0`,
/// `NAME: 2.43.0` or `${NAME:-2.43.0}`. Several different values: the newest.
fn lookup(text: &str, dynamic: &str) -> Version {
    let Some((head, rest)) = dynamic.split_once('$') else {
        return Version::Unknown;
    };
    if !matches!(head, "" | "v") {
        return Version::Unknown;
    }
    let rest = rest.trim_start_matches('{');
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    let (name, tail) = rest.split_at(end);
    if name.is_empty() {
        return Version::Unknown;
    }
    let mut best: Option<GitVersion> = None;
    let mut see = |t: &str| {
        if let Version::Static(v) = version_of(t.trim_start_matches(['"', '\'', '['])) {
            best = best.max(Some(v));
        }
    };
    if let Some(d) = tail.strip_prefix(":-").or_else(|| tail.strip_prefix('-')) {
        see(d);
    }
    for (i, _) in text.match_indices(name) {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '{';
        if text[..i].ends_with(word) {
            continue;
        }
        let after = &text[i + name.len()..];
        if let Some(v) = after.strip_prefix(['=', ':', ' ']) {
            see(v.trim_start_matches([' ', '\t']));
        }
    }
    best.map_or(Version::Unknown, Version::Static)
}

/// Text without comment lines, with byte positions kept.
fn uncommented(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|l| {
            if l.trim_start().starts_with('#') {
                let body = l.trim_end_matches(['\r', '\n']).len();
                " ".repeat(body) + &l[body..]
            } else {
                l.to_string()
            }
        })
        .collect()
}

/// `rustc`, `cargo`, `rustup`, `rust` packages, `rust:1` images, paths to them.
fn mentions_rust(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || "\"'`;&|()[]{},/=:@$".contains(c))
        .any(|w| {
            let w = w.to_ascii_lowercase();
            let w = w.trim_start_matches('.');
            w == "rust"
                || w.contains("rustup")
                || ["rustc", "cargo", "rust-"].iter().any(|p| w.starts_with(p))
        })
}

/// `NO_RUST=1`, `NO_RUST = YesPlease`, `-Drust=disabled`.
fn opts_out(text: &str) -> bool {
    text.contains("-Drust=disabled")
        || text.match_indices("NO_RUST").any(|(i, m)| {
            let before = text[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            // `NO_RUST = x` (config.mak); in `make NO_RUST= x` the value is empty
            let after = &text[i + m.len()..];
            let spaced = after.starts_with(' ');
            let value = after.trim_start_matches([' ', ':', '?']);
            let value = value.strip_prefix('=').unwrap_or("");
            let value = if spaced { value.trim_start() } else { value };
            let value = value.trim_start_matches(['"', '\'']);
            !before && value.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '$')
        })
}

/// One `FROM` stage: file range, base image, alias.
struct Stage {
    range: Range<usize>,
    base: String,
    alias: Option<String>,
}

fn stages(text: &str) -> Vec<Stage> {
    let mut out: Vec<Stage> = Vec::new();
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words
            .first()
            .is_some_and(|w| w.eq_ignore_ascii_case("FROM"))
        {
            if let Some(last) = out.last_mut() {
                last.range.end = pos;
            }
            let args: Vec<&str> = words[1..]
                .iter()
                .copied()
                .filter(|w| !w.starts_with("--"))
                .collect();
            let alias = args
                .get(1)
                .filter(|w| w.eq_ignore_ascii_case("AS"))
                .and_then(|_| args.get(2));
            out.push(Stage {
                range: pos..text.len(),
                base: args.first().unwrap_or(&"").to_string(),
                alias: alias.map(|a| a.to_string()),
            });
        }
        pos += line.len();
    }
    out
}

/// Text a unit's toolchain can come from: for a Dockerfile, its stage and the
/// stages it is based on; otherwise the whole file.
fn context(file: &FileCtx<'_>, text: &str, at: usize) -> (String, Range<usize>) {
    let whole = || (text.to_string(), 0..text.len());
    if file.kind != FileKind::Dockerfile {
        return whole();
    }
    let all = stages(text);
    let Some(mut i) = all.iter().rposition(|s| s.range.start <= at) else {
        return whole();
    };
    let own = all[i].range.clone();
    let mut out = text[own.clone()].to_string();
    // a base is always an earlier stage, so this ends
    while let Some(j) = all[..i].iter().rposition(|s| {
        s.alias
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(&all[i].base))
    }) {
        out.push_str(&text[all[j].range.clone()]);
        i = j;
    }
    (out, own)
}

struct Source {
    at: At,
    /// `(region, offset)`; `None` for a Dockerfile `ADD`.
    order: Option<(usize, usize)>,
    /// Tree it is cloned into, when known.
    dir: Option<Cwd>,
    version: Version,
}

const DOWNLOADERS: &[&str] = &["curl", "wget", "aria2c", "axel", "fetch", "tar", "bsdtar"];

fn clone_source(g: &GitCall, url: &str, dir: &Cwd) -> Option<Source> {
    is_git_repo(url).then(|| Source {
        at: At::File(0..0), // set by the caller
        order: None,
        dir: Some(dir.clone()),
        version: match g.opt_value(&["-b", "--branch"]) {
            Some(Some(b)) => version_of(b),
            Some(None) => g
                .args
                .iter()
                .skip_while(|w| !(w.is("-b") || w.is("--branch")))
                .nth(1)
                .map_or(Version::Unknown, |w| version_of(w.display())),
            None => g
                .args
                .iter()
                .find_map(|w| w.display().strip_prefix("--branch="))
                .map_or(Version::Unknown, version_of),
        },
    })
}

/// `ADD https://…/git-2.43.0.tar.gz /src`, `ADD https://github.com/git/git.git#v2.43.0 /src`.
fn add_sources(text: &str, stage: Range<usize>) -> Vec<Source> {
    let mut out = Vec::new();
    let mut pos = stage.start;
    for line in text[stage].split_inclusive('\n') {
        let mut words = line.split_whitespace();
        if words.next().is_some_and(|w| w.eq_ignore_ascii_case("ADD")) {
            for w in words {
                let (url, tag) = w.split_once('#').unwrap_or((w, ""));
                let version = if is_git_repo(url) {
                    version_of(tag.split(':').next().unwrap_or(tag))
                } else if let Some(v) = archive(w) {
                    v
                } else {
                    continue;
                };
                let start = pos + (w.as_ptr() as usize - line.as_ptr() as usize);
                out.push(Source {
                    at: At::File(start..start + w.len()),
                    order: None,
                    dir: None,
                    version,
                });
            }
        }
        pos += line.len();
    }
    out
}

/// Targets of `make` that compile nothing of Git itself.
fn is_side_target(t: &str) -> bool {
    matches!(
        t,
        "clean" | "distclean" | "configure" | "doc" | "man" | "html" | "info"
    ) || [
        "install-man",
        "install-doc",
        "install-html",
        "install-info",
        "quick-install-",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

/// Program and arguments, past the wrappers and `env A=b`, `timeout 5m`, ….
fn build_command(c: &CommandCall) -> Option<(&str, &[Word], bool)> {
    let (name, args) = program(c)?;
    let full = match name {
        "make" | "gmake" => {
            let mut targets = args
                .iter()
                .filter_map(|w| w.text.as_deref())
                .filter(|t| !t.starts_with('-') && !t.contains('=') && !t.contains('/'))
                .filter(|t| t.parse::<u32>().is_err()) // `-j 4`
                .peekable();
            if targets.peek().is_some() && targets.all(is_side_target) {
                return None;
            }
            true
        }
        "ninja" => true,
        "configure" => false,
        "meson" => match args.first().and_then(|w| w.text.as_deref()) {
            Some("setup") => false,
            Some("compile" | "install") => true,
            _ => return None,
        },
        _ => return None,
    };
    Some((name, args, full))
}

/// Directory a build runs in, as far as `cd` in the same region and `make -C`
/// tell: `None` when neither names one.
fn build_dir(u: &UnitCtx<'_>, region: usize, c: &CommandCall, args: &[Word]) -> Option<Cwd> {
    let cd = u
        .facts
        .events
        .iter()
        .filter(|e| e.region == region && e.span.start < c.span.start)
        .filter_map(|e| match &e.event {
            Event::Cd { to } => Some(to.clone()),
            _ => None,
        })
        .next_back();
    let dash_c = args
        .iter()
        .position(|w| w.is("-C") || w.is("--directory"))
        .and_then(|i| args.get(i + 1));
    match (cd, dash_c) {
        (cd, Some(d)) => Some(cd.unwrap_or_else(Cwd::start).join(d)),
        (cd, None) => cd,
    }
}

/// The build is of something else: another project's tree, or a part of Git's
/// tree without Rust (`contrib/`, `Documentation/`).
fn other_tree(dir: &Cwd, sources: &[&Source]) -> bool {
    let Cwd::Known(d) = dir else { return false };
    let parts: Vec<&str> = d.split('/').filter(|p| !p.is_empty()).collect();
    if parts
        .iter()
        .any(|p| matches!(*p, "contrib" | "Documentation"))
    {
        return true;
    }
    // `cd openssl-3.0.1`: a versioned directory that is not Git's
    let last = parts.last().copied().unwrap_or("");
    let versioned = last.split_once('-').is_some_and(|(n, v)| {
        !n.eq_ignore_ascii_case("git") && v.starts_with(|c: char| c.is_ascii_digit() || c == '$')
    });
    if versioned {
        return true;
    }
    // Clones say where the tree is; a later WORKDIR may hide the parents, so
    // only its last component has to appear.
    let clones: Vec<&str> = sources
        .iter()
        .filter_map(|s| match &s.dir {
            Some(Cwd::Known(p)) => p.rsplit('/').next().filter(|n| !n.is_empty()),
            _ => None,
        })
        .collect();
    !parts.is_empty() && clones.len() == sources.len() && !clones.iter().any(|n| parts.contains(n))
}

fn check(code: &'static str, file: &FileCtx<'_>, u: &UnitCtx<'_>, sink: &mut Sink) {
    if matches!(file.kind, FileKind::Code(_) | FileKind::GitConfig) {
        return;
    }
    let mut builds: Vec<(usize, &CommandCall, &[Word], bool)> = Vec::new();
    for (region, f) in u.facts.regions.iter().enumerate() {
        for c in &f.commands {
            if let Some((_, args, full)) = build_command(c) {
                builds.push((region, c, args, full));
            }
        }
    }
    if builds.is_empty() {
        return;
    }
    let text = uncommented(&file.source.text);
    // GitHub-hosted runner images ship Rust; job containers do not.
    // `ubuntu-slim` is the exception: no Rust (actions/runner-images).
    if file.kind == FileKind::GhaWorkflow && !text.contains("container:") {
        let (region, c, ..) = builds[0];
        let at = u.unit.regions[region].map.to_file(c.span.start);
        let slim = text
            .get(..at)
            .and_then(|t| t.rsplit_once("runs-on:"))
            .is_some_and(|(_, r)| r.lines().next().is_some_and(|l| l.contains("ubuntu-slim")));
        if !slim {
            return;
        }
    }

    // Sources, in order; a later `git checkout v2.x` picks the version.
    let mut sources: Vec<Source> = Vec::new();
    for e in &u.facts.events {
        let Some(g) = e.git.map(|i| &u.facts.regions[e.region].git_calls[i]) else {
            continue;
        };
        if let Event::Clone {
            url: Some(url),
            repo,
            ..
        } = &e.event
        {
            if let Some(mut s) = clone_source(g, url, repo) {
                s.at = At::Region {
                    region: e.region,
                    span: e.span.clone(),
                };
                s.order = Some((e.region, e.span.start));
                sources.push(s);
            }
        } else if matches!(g.sub_text(), Some("checkout" | "switch" | "reset"))
            && let Some(s) = sources.last_mut()
            && s.dir
                .as_ref()
                .is_some_and(|d| e.cwd.inside(d) != Some(false))
            && let Some(v) = g
                .positionals(&["-b", "-c"])
                .first()
                .map(|w| version_of(w.display()))
            && v != Version::Unknown
        {
            s.version = v;
        }
    }
    for (region, f) in u.facts.regions.iter().enumerate() {
        for c in &f.commands {
            let Some((_, args)) = program(c).filter(|(n, _)| DOWNLOADERS.contains(n)) else {
                continue;
            };
            if let Some((w, version)) = args.iter().find_map(|w| Some((w, archive(w.display())?))) {
                sources.push(Source {
                    at: At::Region {
                        region,
                        span: w.span.clone(),
                    },
                    order: Some((region, w.span.start)),
                    dir: None,
                    version,
                });
            }
        }
    }
    let map = &u.unit.regions[builds[0].0].map;
    let (context, own) = context(file, &text, map.to_file(builds[0].1.span.start));
    if file.kind == FileKind::Dockerfile {
        sources.extend(add_sources(&text, own));
    }
    if sources.is_empty() {
        return;
    }
    sources.sort_by_key(|s| s.order);

    // The build that compiles, else the configure step, after a source.
    let ours = |&&(region, c, args, _): &&(usize, &CommandCall, &[Word], bool)| {
        let before: Vec<&Source> = sources
            .iter()
            .filter(|s| s.order.is_none_or(|o| o < (region, c.span.start)))
            .collect();
        !before.is_empty() && build_dir(u, region, c, args).is_none_or(|d| !other_tree(&d, &before))
    };
    let Some(&(region, c, ..)) = builds
        .iter()
        .filter(ours)
        .find(|b| b.3)
        .or_else(|| builds.iter().find(|b| ours(b)))
    else {
        return;
    };
    if mentions_rust(&context) {
        return;
    }
    let Some(source) = sources
        .iter()
        .rfind(|s| s.order.is_none_or(|o| o < (region, c.span.start)))
    else {
        return;
    };
    let version = match &source.version {
        Version::Dynamic(d) => lookup(&text, d),
        v => v.clone(),
    };
    let what = match version {
        Version::Static(v) => format!("Git {}.{}", v.major, v.minor),
        _ => "Git (version not pinned here)".to_string(),
    };
    let known = match version {
        Version::Static(v) => Some(v),
        _ => None,
    };
    let (severity, message) = if opts_out(&context) && known.is_none_or(|v| v.major < 3) {
        (
            Severity::Warning,
            format!("builds {what} from source without Rust; Git 3.0 removes this opt-out"),
        )
    } else if known.is_some_and(|v| v < NEEDS_RUST) {
        (
            Severity::Warning,
            format!(
                "builds {what} from source and no Rust toolchain is installed here: this breaks \
                 when the version is bumped to 2.55 or later"
            ),
        )
    } else {
        (
            Severity::Error,
            format!(
                "builds {what} from source, but no Rust toolchain is installed here: Git's build \
                 needs one since 2.55"
            ),
        )
    };
    let fix = [
        ("apk ", "apk"),
        ("dnf ", "dnf"),
        ("yum ", "dnf"),
        ("apt", "apt"),
    ]
    .iter()
    .find(|(tool, _)| context.contains(tool))
    .map(|(_, id)| *id);
    sink.push(Hit {
        code,
        at: At::Region {
            region,
            span: c.span.clone(),
        },
        message,
        minus: u8::from(c.degraded),
        fix,
        related: vec![(
            source.at.clone(),
            "Git's source comes from here".to_string(),
        )],
        severity: Some(severity),
    });
}

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git: ALL_GIT,
    }
}

pub(super) static G3501: BuildRule = BuildRule {
    meta: RuleMeta {
        code: "G3501",
        slug: "git-source-build-needs-rust",
        title: "Git built from source without a Rust toolchain",
        status: PremiseStatus::AlreadyBroken { since: "2.55" },
        severity: Severity::Error,
        confidence: Confidence::Medium,
        default: DefaultState::On,
        change: change::RUST,
        explain: "Git's Makefile and Meson builds need a Rust toolchain by default since 2.55. The opt-outs, `NO_RUST` and `-Drust=disabled`, go away in Git 3.0.\n\n\
                  The severity is `error` for Git 2.55 and later and for unknown versions, and `warning` for older versions and builds that opt out. GitHub workflow jobs without a `container:` are not reported, because the hosted runners ship Rust. `ubuntu-slim` is the exception and is reported.",
        fixes: &[
            fix(
                "apt",
                "install Rust before the build: `apt-get install -y rustc cargo` (Debian, Ubuntu); Git's minimum is `rust-version` in its `Cargo.toml`",
            ),
            fix(
                "apk",
                "install Rust before the build: `apk add rust cargo` (Alpine); Git's minimum is `rust-version` in its `Cargo.toml`",
            ),
            fix(
                "dnf",
                "install Rust before the build: `dnf install -y rust cargo` (Fedora, RHEL); Git's minimum is `rust-version` in its `Cargo.toml`",
            ),
            fix(
                "rustup",
                "install a toolchain with rustup when the distribution's is too old",
            ),
            fix("lts", "on platforms without Rust, stay on the Git 2.99 LTS"),
        ],
        premise: Premise::NotApplicable(
            "build-system fact, checked in Git's Makefile and meson.build",
        ),
        examples: &[
            Example::fires(
                "Dockerfile",
                "FROM debian:12\nARG GIT_VERSION=2.55.0\nRUN apt-get install -y gcc make\nRUN curl -fsSL https://mirrors.edge.kernel.org/pub/software/scm/git/git-${GIT_VERSION}.tar.xz | tar xJ \\\n    && cd git-${GIT_VERSION} && make prefix=/usr install\n",
            ),
            Example::fires(
                "build.sh",
                "git clone --depth 1 https://github.com/git/git.git\ncd git\nmake -j\"$(nproc)\" && make install\n",
            ),
            Example::fires(
                "Dockerfile",
                "FROM alpine\nADD https://www.kernel.org/pub/software/scm/git/git-2.43.0.tar.gz /src/\nWORKDIR /src\nRUN tar xf git-2.43.0.tar.gz && cd git-2.43.0 && ./configure && make\n",
            ),
            Example::fires(
                "a.sh",
                "wget https://github.com/git/git/archive/refs/tags/v2.55.1.tar.gz\ntar xzf v2.55.1.tar.gz\ncd git-2.55.1 && make NO_RUST=1 install\n",
            ),
            Example::fires(
                ".gitlab-ci.yml",
                "build:\n  image: debian:12\n  script:\n    - git clone https://git.kernel.org/pub/scm/git/git.git\n    - cd git\n    - meson setup build\n    - ninja -C build\n",
            ),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    runs-on: ubuntu-slim\n    steps:\n      - run: git clone https://github.com/git/git && make -C git\n",
            ),
            Example::fires(
                "Makefile",
                "git:\n\tgit clone --depth 1 https://github.com/git/git\n\t$(MAKE) -C git install\n",
            ),
            Example::silent(
                "Dockerfile",
                "FROM debian:12\nRUN apt-get install -y make gcc rustc cargo\nRUN git clone https://github.com/git/git && cd git && make install\n",
            ),
            Example::silent(
                "Dockerfile",
                "FROM rust:1.80 AS base\nRUN true\nFROM base\nRUN git clone https://github.com/git/git && make -C git install\n",
            ),
            Example::silent(
                "a.sh",
                "git clone https://github.com/git/git\ncd git/contrib/credential/libsecret && make\n",
            ),
            Example::silent(
                "a.sh",
                "curl -LO https://github.com/git-lfs/git-lfs/archive/git-lfs-3.4.0.tar.gz\ncd git-lfs-3.4.0 && make\n",
            ),
            Example::silent(
                "a.sh",
                "git clone https://github.com/o/app && cd app && make\n",
            ),
            Example::silent(
                "a.sh",
                "git clone https://github.com/git/git\ngit -C git log -1\n",
            ),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: git clone https://github.com/git/git && make -C git\n",
            ),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  l:\n    runs-on: ubuntu-slim\n    steps:\n      - run: make lint\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: git clone https://github.com/git/git && make -C git\n",
            ),
            Example::silent(
                "Makefile",
                "app:\n\tgit clone https://github.com/o/app\n\t$(MAKE) -C app\n",
            ),
        ],
    },
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Finding;

    fn found(path: &str, text: &str) -> Vec<Finding> {
        let mut f = crate::engine::scan_text(path, text);
        f.retain(|f| f.code == "G3501");
        f
    }

    #[test]
    fn git_sources() {
        for u in [
            "https://github.com/git/git",
            "git@github.com:git/git.git",
            "https://git.kernel.org/pub/scm/git/git.git",
        ] {
            assert!(is_git_repo(u), "{u}");
        }
        assert!(!is_git_repo("https://github.com/git/git-scm.com"));
        assert!(!is_git_repo("https://github.com/o/git"));
        let v = |a, b, c| Some(Version::Static(GitVersion::new(a, b, c)));
        assert_eq!(archive("https://k/git-2.43.0.tar.gz"), v(2, 43, 0));
        assert_eq!(archive("https://k/git-2.55.0-rc1.tar.xz"), v(2, 55, 0));
        assert_eq!(
            archive("https://github.com/git/git/archive/v2.55.1.tar.gz"),
            v(2, 55, 1)
        );
        assert_eq!(archive("https://k/git-lfs-3.4.0.tar.gz"), None);
        assert_eq!(archive("https://k/git-htmldocs-2.43.0.tar.gz"), None);
    }

    #[test]
    fn versions_through_variables() {
        let v = |a, b, c| Version::Static(GitVersion::new(a, b, c));
        assert_eq!(lookup("ARG V=2.43.0\n", "${V}"), v(2, 43, 0));
        assert_eq!(lookup("ENV V 2.43.1\n", "v$V"), v(2, 43, 1));
        assert_eq!(lookup("  V: \"2.56\"\n", "$V"), v(2, 56, 0));
        assert_eq!(lookup("", "${V:-2.40.0}"), v(2, 40, 0));
        assert_eq!(lookup("MY_V=2.43.0\nARG V\n", "$V"), Version::Unknown);
    }

    #[test]
    fn rust_and_opt_out_words() {
        for t in [
            "apk add rust",
            "COPY --from=rust:1 /a /b",
            "~/.cargo/bin",
            "curl https://sh.rustup.rs",
            "apt install rust-all",
        ] {
            assert!(mentions_rust(t), "{t}");
        }
        for t in ["make NO_RUST=1", "meson setup -Drust=disabled b", "trust"] {
            assert!(!mentions_rust(t), "{t}");
        }
        assert!(opts_out("echo 'NO_RUST = YesPlease' >> config.mak"));
        assert!(!opts_out("make NO_RUST= install"));
    }

    #[test]
    fn severity_follows_version_and_opt_out() {
        let sev = |tag: &str, make: &str| {
            let t = format!("git clone {tag} https://github.com/git/git g\ncd g\n{make}\n");
            let f = found("a.sh", &t);
            assert_eq!(f.len(), 1, "{t}");
            f[0].severity
        };
        assert_eq!(sev("", "make"), Severity::Error);
        assert_eq!(sev("-b v2.55.0", "make"), Severity::Error);
        assert_eq!(sev("--branch=v2.54.1", "make"), Severity::Warning);
        assert_eq!(sev("-b \"$X\"", "make"), Severity::Error);
        assert_eq!(sev("", "make NO_RUST=1"), Severity::Warning);
        assert_eq!(sev("", "git checkout v2.40.0\nmake"), Severity::Warning);
    }

    #[test]
    fn finding_points_at_the_build_and_the_source() {
        let t = "FROM alpine\nRUN apk add make\nADD https://k/git-2.60.0.tar.gz /s/\nRUN cd /s/git-2.60.0 && ./configure && make install\n";
        let f = found("Dockerfile", t);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].start.line, f[0].start.column), (4, 40));
        assert_eq!(f[0].related[0].start.line, 3);
        assert_eq!(f[0].confidence, Confidence::Medium);
        assert_eq!(f[0].fix.map(|x| x.id), Some("apk"));
    }

    #[test]
    fn other_trees_and_stages_are_silent() {
        let clone = "git clone https://github.com/git/git\n";
        for rest in [
            "cd zlib-1.3 && make\n",
            "make -C git/Documentation\n",
            "cd git && make install-man\n",
            "cd app && make\n",
        ] {
            assert!(
                found("a.sh", &format!("{clone}{rest}")).is_empty(),
                "{rest}"
            );
        }
        assert!(
            found("a.sh", &format!("make\n{clone}")).is_empty(),
            "built before"
        );
        // Rust in an unrelated stage does not help
        let t = "FROM rust AS tools\nRUN cargo install x\nFROM debian\nRUN git clone https://github.com/git/git && cd git && make\n";
        assert_eq!(found("Dockerfile", t).len(), 1);
        // a comment is not a toolchain
        let t = format!("# needs cargo\n{clone}cd git && make\n");
        assert_eq!(found("a.sh", &t).len(), 1);
    }

    #[test]
    fn hosted_runners_have_rust_but_containers_do_not() {
        let t = "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    container: debian:12\n    steps:\n      - run: git clone https://github.com/git/git && make -C git\n";
        assert_eq!(found(".github/workflows/ci.yml", t).len(), 1);
    }
}
