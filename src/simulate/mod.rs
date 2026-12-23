//! Simulate mode (arch §8): run a command under the defaults of Git 3.0.
//!
//! Unlike the scan, this executes programs: the Git on `PATH` (or `--git`) in
//! a scratch directory, then the user's command. Only for trusted code (T10).

mod env;
mod probe;
mod resolve;
mod run;

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::cli::SimulateArgs;
use crate::report::text;
use crate::version::GitVersion;
use crate::{Error, Exit};
use env::{EnvChange, Mechanism, Plan};
use probe::{Checked, Effect, Git};
use resolve::Lookup;

/// A changed default that `simulate` can set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Aspect {
    /// New repositories use SHA-256
    Sha256,
    /// New repositories store refs as reftable
    Reftable,
    /// The first branch is `main`
    Main,
    /// Git refuses bare repositories it finds by itself
    Bare,
}

impl Aspect {
    pub const ALL: [Aspect; 4] = [Aspect::Sha256, Aspect::Reftable, Aspect::Main, Aspect::Bare];

    /// Name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Aspect::Sha256 => "sha256",
            Aspect::Reftable => "reftable",
            Aspect::Main => "main",
            Aspect::Bare => "bare",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Aspect::Sha256 => "new repositories use SHA-256 object IDs",
            Aspect::Reftable => "new repositories store refs in the reftable format",
            Aspect::Main => "the first branch of a new repository is main",
            Aspect::Bare => "bare repositories need --git-dir (safe.bareRepository=explicit)",
        }
    }
}

fn fail(message: impl Into<String>) -> Error {
    Error::Simulate {
        exit: Exit::SIMULATE,
        message: message.into(),
    }
}

fn say(kind: &str, message: &str) {
    eprintln!("git3-audit: {kind}{}", text::log(message));
}

/// Run `simulate`. The status is that of the command.
pub fn run(args: &SimulateArgs) -> Result<Exit, Error> {
    let signals = run::Signals::install()?;
    let result = prepare_and_run(args, &signals);
    match (result, signals.stopped()) {
        // Ctrl-C while the checks ran also ended the Git they had started.
        (Err(_), Some(status)) => Ok(Exit::Command(status)),
        (result, _) => result,
    }
}

fn prepare_and_run(args: &SimulateArgs, signals: &run::Signals) -> Result<Exit, Error> {
    let scratch = tempfile::Builder::new()
        .prefix("git3-audit-")
        .tempdir()
        .map_err(|e| fail(format!("cannot create a temporary directory: {e}")))?;
    let result = match &args.git {
        Some(bin) => faithful(bin, scratch.path()),
        None => injected(args, scratch.path()),
    }
    .and_then(|change| {
        let cmd = resolve_command(&args.cmd[0], &change)?;
        say("simulate: running: ", &shown(&args.cmd));
        run::run(&cmd, &args.cmd[1..], &change, signals)
    });
    // Explicit, because a failed removal is only visible here.
    let path = scratch.path().to_owned();
    if let Err(e) = scratch.close() {
        say(
            "warning: ",
            &format!("simulate: cannot remove {}: {e}", path.display()),
        );
    }
    result
}

/// The aspects the user asked for.
fn selected(args: &SimulateArgs) -> Result<Vec<Aspect>, Error> {
    let wanted: Vec<Aspect> = Aspect::ALL
        .into_iter()
        .filter(|a| args.only.is_empty() || args.only.contains(a))
        .filter(|a| !args.without.contains(a))
        .collect();
    if wanted.is_empty() {
        return Err(fail("--without leaves nothing to simulate"));
    }
    Ok(wanted)
}

/// §8.1: the installed Git with the 3.0 defaults below every other setting.
fn injected(args: &SimulateArgs, scratch: &Path) -> Result<EnvChange, Error> {
    let wanted = selected(args)?;
    let path = std::env::var_os("PATH");
    let Lookup::Found(bin) = resolve::on_path(OsStr::new("git"), path.as_deref()) else {
        return Err(fail(
            "there is no git on PATH; install Git or name one with --git",
        ));
    };
    let git = Git::open(bin)?;
    let nosystem = env::nosystem(std::env::var_os("GIT_CONFIG_NOSYSTEM").as_deref());
    let plan = Plan::new(&wanted, git.version, nosystem);
    if let Some((aspect, why)) = plan
        .unavailable()
        .find(|(a, _)| args.only.contains(a) || plan.simulated().next().is_none())
    {
        return Err(fail(format!(
            "cannot simulate {}: {why}; try --git with a Git that has the 3.0 defaults",
            aspect.name()
        )));
    }
    let original = if plan.uses_file() {
        git.system_config()
    } else {
        None
    };
    if plan.uses_file() && original.is_none() {
        say(
            "warning: ",
            "simulate: the system config of this Git was not found, so the command runs without its settings",
        );
    }
    let env = plan.build(scratch, original.as_deref().filter(|p| !env::is_null(p)))?;
    let checked = git.check(&plan, &env, scratch)?;
    if nosystem {
        say(
            "warning: ",
            "simulate: GIT_CONFIG_NOSYSTEM is set, so Git ignores the system-wide settings this tool uses; environment variables replace them where they exist. Unset it for an exact simulation",
        );
    }
    say("", &injected_notice(&git, &plan, &checked));
    Ok(env.actual)
}

fn injected_notice(git: &Git, plan: &Plan, checked: &Checked) -> String {
    let mut out = format!(
        "simulate: {}, with these defaults of Git 3.0 (checked in a scratch repository):",
        git.describe()
    );
    for (aspect, effect) in &checked.effects {
        let _ = write!(out, "\n  {:<9} {}", aspect.name(), aspect.what());
        if let Some(Mechanism::Env(var)) = plan.mechanism(*aspect) {
            let _ = write!(
                out,
                "\n  {:<9} approximate: {var} also overrides `-c` and config settings of your scripts",
                ""
            );
        }
        pinned(&mut out, effect);
    }
    for aspect in &checked.native {
        let _ = write!(
            out,
            "\n  {:<9} compiled into this Git, so it applies in any case",
            aspect.name()
        );
    }
    let native = |a: &Aspect| checked.native.contains(a);
    for (aspect, why) in plan.unavailable().filter(|(a, _)| !native(a)) {
        let _ = write!(out, "\n  {:<9} NOT simulated: {why}", aspect.name());
    }
    let off: Vec<&str> = Aspect::ALL
        .into_iter()
        .filter(|a| plan.mechanism(*a).is_none() && !native(a))
        .map(Aspect::name)
        .collect();
    if !off.is_empty() {
        let _ = write!(out, "\n  left out on request: {}", off.join(", "));
    }
    out.push_str(
        "\nsimulate: not covered: what Git 3.0 removes (git whatchanged, git pack-redundant, git name-rev --stdin, .git/branches, .git/remotes, grafts, core.commentChar=auto, writing symlink refs), and Git calls that do not get this environment (env -i, sudo, containers, WSL, ssh, or a GIT_CONFIG_NOSYSTEM or GIT_CONFIG_SYSTEM set by the command). For the removals and for cleaned environments use --git with a Git built with WITH_BREAKING_CHANGES",
    );
    out
}

fn pinned(out: &mut String, effect: &Effect) {
    if let Effect::Pinned { value, by } = effect {
        let _ = write!(
            out,
            "\n  {:<9} no effect by default: {} sets {}, which also wins over Git 3.0",
            "",
            text::one_line(by),
            text::one_line(value)
        );
    }
}

/// §8.3: the given Git first on `PATH`, nothing injected.
fn faithful(bin: &Path, scratch: &Path) -> Result<EnvChange, Error> {
    let bin = resolve::file(bin)
        .ok_or_else(|| fail(format!("--git {}: there is no such program", bin.display())))?;
    if bin.file_stem() != Some(OsStr::new("git")) {
        return Err(fail(format!(
            "--git {}: the file must be named git, because the command finds it on PATH by that name",
            bin.display()
        )));
    }
    let git = Git::open(bin)?;
    let change = env::git_first(&git.bin)?;
    let found = git.check_faithful(&change, scratch)?;
    let mut out = format!(
        "simulate: {}, first on PATH, nothing else changed; its defaults (checked in a scratch repository):",
        git.describe()
    );
    for (aspect, effect) in &found.effects {
        match effect {
            Effect::Missing(value) => {
                let _ = write!(
                    out,
                    "\n  {:<9} NOT the 3.0 default: this Git uses {}",
                    aspect.name(),
                    text::one_line(value)
                );
            }
            _ => {
                let _ = write!(out, "\n  {:<9} {}", aspect.name(), aspect.what());
            }
        }
        pinned(&mut out, effect);
    }
    let _ = write!(
        out,
        "\n  {:<9} {}",
        "removals",
        if found.removals {
            "git whatchanged is gone, as in Git 3.0"
        } else {
            "NOT as in Git 3.0: this Git still has git whatchanged"
        }
    );
    out.push_str(
        "\nsimulate: not covered: Git calls that do not use this PATH (an absolute path to another Git, a PATH set by the command, sudo, containers, WSL, ssh)",
    );
    say("", &out);
    let missing: Vec<&str> = found
        .effects
        .iter()
        .filter(|(_, e)| matches!(e, Effect::Missing(_)))
        .map(|(a, _)| a.name())
        .collect();
    if !missing.is_empty() || !found.removals {
        let what = if missing.len() == Aspect::ALL.len() {
            "does not have the defaults of Git 3.0, so this run says nothing about it".into()
        } else if missing.is_empty() {
            "has the 3.0 defaults but not the removals".into()
        } else {
            format!("lacks 3.0 defaults: {}", missing.join(", "))
        };
        say(
            "warning: ",
            &format!(
                "simulate: {} {what}. A build with WITH_BREAKING_CHANGES has all of them; without --git the defaults are simulated",
                git.bin.display()
            ),
        );
    }
    if change.removes("GIT_EXEC_PATH") && std::env::var_os("GIT_EXEC_PATH").is_some() {
        say(
            "note: ",
            "simulate: GIT_EXEC_PATH is not passed on, it belongs to another Git",
        );
    }
    Ok(change)
}

/// The program to start. Unix leaves the search to `execvp`.
fn resolve_command(name: &OsStr, change: &EnvChange) -> Result<PathBuf, Error> {
    let shown = text::one_line(&name.to_string_lossy());
    if name.is_empty() {
        return Err(fail("the command is empty"));
    }
    if cfg!(not(windows)) {
        return Ok(name.into());
    }
    let path = change.get("PATH");
    match resolve::on_path(name, path.as_deref()) {
        Lookup::Found(p) => {
            if resolve::is_wsl(&p) {
                say(
                    "warning: ",
                    &format!(
                        "simulate: {} runs in WSL, which does not get this environment: nothing is simulated there. Name the bash of Git for Windows by its path, or run git3-audit inside WSL",
                        p.display()
                    ),
                );
            }
            Ok(p)
        }
        Lookup::NotExecutable(p) => Err(run::cannot_execute(&p, None)),
        Lookup::NotFound => Err(Error::Simulate {
            exit: Exit::NOT_FOUND,
            message: format!("command not found: {shown}"),
        }),
    }
}

fn shown(cmd: &[OsString]) -> String {
    let words: Vec<String> = cmd
        .iter()
        .map(|w| {
            let w = text::one_line(&w.to_string_lossy());
            if w.is_empty() || w.contains([' ', '\t', '"', '\'']) {
                format!("{w:?}")
            } else {
                w
            }
        })
        .collect();
    words.join(" ")
}

/// `git version` output as a version. Development builds have names such as
/// `2.55.GIT`: they count as new, and the self-check decides.
fn parse_version(output: &str) -> GitVersion {
    output.parse().unwrap_or(GitVersion::new(3, 0, 0))
}
