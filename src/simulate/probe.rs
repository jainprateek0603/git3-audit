//! Self-check (arch §8.1): ask Git itself, in scratch repositories, whether
//! each default took effect. Version strings of vendor builds are not proof.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::env::{EnvChange, Environments, Plan, isolated};
use super::resolve::{self, Lookup};
use super::{Aspect, fail, parse_version};
use crate::version::GitVersion;
use crate::{Error, report::text};

/// A Git program.
#[derive(Debug)]
pub struct Git {
    pub bin: PathBuf,
    pub version: GitVersion,
    /// `git version` without its first two words.
    label: String,
}

/// What a default does in the environment of the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Applies,
    /// A setting of the user or the machine wins, as it does on Git 3.0.
    Pinned {
        value: String,
        by: String,
    },
    /// Only with `--git`: this Git has another default.
    Missing(String),
}

/// Result of the check without `--git`.
#[derive(Debug)]
pub struct Checked {
    pub effects: Vec<(Aspect, Effect)>,
    /// Not simulated, but the 3.0 default is compiled into this Git.
    pub native: Vec<Aspect>,
    /// What the command will see.
    pub seen: Observed,
}

/// Result of the check of `--git`.
#[derive(Debug)]
pub struct Faithful {
    pub effects: Vec<(Aspect, Effect)>,
    /// Commands removed by Git 3.0 are gone.
    pub removals: bool,
    /// What the command will see.
    pub seen: Observed,
}

/// Variables that would point the check at the repository of the caller.
const REPO_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

impl Git {
    /// The Git that a command finds now.
    pub fn on_path() -> Result<Option<Git>, Error> {
        let path = std::env::var_os("PATH");
        match resolve::on_path(OsStr::new("git"), path.as_deref()) {
            Lookup::Found(bin) => Git::open(bin).map(Some),
            _ => Ok(None),
        }
    }

    pub fn open(bin: PathBuf) -> Result<Git, Error> {
        let mut git = Git {
            bin,
            version: GitVersion::new(0, 0, 0),
            label: String::new(),
        };
        let out = git.run(&EnvChange::default(), &["version"])?;
        let line = first_line(&out.stdout);
        if !out.status.success() || !line.starts_with("git version ") {
            return Err(fail(format!(
                "{} does not work: `git version` printed {:?} ({})",
                git.bin.display(),
                line,
                first_line(&out.stderr)
            )));
        }
        git.version = parse_version(&line);
        git.label = line["git version ".len()..].to_string();
        Ok(git)
    }

    /// For the notice: version and path.
    pub fn describe(&self) -> String {
        text::one_line(&format!("Git {} ({})", self.label, self.bin.display()))
    }

    fn run<S: AsRef<OsStr>>(&self, env: &EnvChange, args: &[S]) -> Result<Output, Error> {
        let mut cmd = Command::new(&self.bin);
        env.apply(&mut cmd);
        cmd.args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| fail(format!("cannot run {}: {e}", self.bin.display())))
    }

    /// The system config this Git reads now. `None` if Git does not say.
    pub fn system_config(&self) -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("GIT_CONFIG_SYSTEM") {
            return Some(path.into());
        }
        let mut env = EnvChange::default();
        // Prints the path. Git does not create this file.
        env.set("GIT_EDITOR", "echo");
        let out = self.run(&env, &["config", "--system", "--edit"]).ok();
        let out = match out.filter(|o| o.status.success()) {
            Some(out) => out,
            // Without `echo` on PATH, e.g. a small Git for Windows.
            None => self
                .run(&EnvChange::default(), &["var", "GIT_CONFIG_SYSTEM"])
                .ok()
                .filter(|o| o.status.success())?,
        };
        let path = path_from(out.stdout)?;
        path.is_absolute().then_some(path)
    }

    /// Check that every simulated default takes effect, first alone, then
    /// together with the settings of the user and the machine.
    pub fn check(&self, plan: &Plan, env: &Environments, scratch: &Path) -> Result<Checked, Error> {
        let (alone, seen) = both(
            || self.observe(&env.isolated, &scratch.join("alone")),
            || self.settings(&env.actual, scratch, "actual"),
        );
        let alone = alone?;
        for aspect in plan.simulated() {
            let got = alone.value(aspect);
            if got != aspect.value() {
                return Err(self.no_effect(aspect, got));
            }
        }
        let native = Aspect::ALL
            .into_iter()
            .filter(|a| plan.simulated().all(|b| b != *a))
            .filter(|a| alone.value(*a) == a.value())
            .collect();
        let seen = seen?;
        Ok(Checked {
            effects: self.pins(plan.simulated(), &env.actual, &seen, scratch)?,
            native,
            seen,
        })
    }

    fn no_effect(&self, aspect: Aspect, got: &str) -> Error {
        fail(format!(
            "{} did not take effect on {}: a scratch repository has {got:?} instead of {:?}. The command was not run. Leave it out with --without {}, or name a Git with the 3.0 defaults with --git",
            aspect.name(),
            self.describe(),
            aspect.value(),
            aspect.name()
        ))
    }

    /// The defaults a program gets in `env`, whatever repository we are in.
    /// `name` is a new directory in `scratch`.
    pub fn settings(&self, env: &EnvChange, scratch: &Path, name: &str) -> Result<Observed, Error> {
        self.observe(&outside(env), &scratch.join(name))
    }

    /// Compare `seen` with the 3.0 defaults. A difference must have a cause we
    /// can name.
    fn pins(
        &self,
        aspects: impl Iterator<Item = Aspect>,
        env: &EnvChange,
        seen: &Observed,
        scratch: &Path,
    ) -> Result<Vec<(Aspect, Effect)>, Error> {
        let env = outside(env);
        aspects
            .map(|aspect| {
                let got = seen.value(aspect);
                let effect = if got == aspect.value() {
                    Effect::Applies
                } else {
                    Effect::Pinned {
                        value: got.to_string(),
                        by: self
                            .pin(aspect, &env, scratch)?
                            .ok_or_else(|| self.no_effect(aspect, got))?,
                    }
                };
                Ok((aspect, effect))
            })
            .collect()
    }

    /// The variable or config file that sets another value.
    fn pin(
        &self,
        aspect: Aspect,
        env: &EnvChange,
        scratch: &Path,
    ) -> Result<Option<String>, Error> {
        for var in aspect.vars() {
            if env.get(var).is_some_and(|v| v != aspect.value()) {
                return Ok(Some(format!("the variable {var}")));
            }
        }
        // `git init` does not read the config of a repository around it, so the
        // answer must not come from the one the user is in.
        let mut env = env.clone();
        env.set("GIT_DIR", scratch.join("actual/repo/.git"));
        let ours = scratch.file_name().unwrap_or_default().to_string_lossy();
        for key in aspect.keys() {
            // `-z`: without it, Git quotes unusual file names.
            let out = self.run(&env, &["config", "-z", "--show-origin", "--get", key])?;
            let out = String::from_utf8_lossy(&out.stdout);
            if let Some((origin, value)) = out.trim_end_matches('\0').split_once('\0')
                && value != aspect.value()
                && !origin.contains(&*ours)
            {
                let origin = origin.strip_prefix("file:").unwrap_or(origin);
                return Ok(Some(match origin {
                    "command line:" => format!("{key} from GIT_CONFIG_COUNT or `git -c`"),
                    file => format!("{key} in {file}"),
                }));
            }
        }
        Ok(None)
    }

    /// Check a Git that should have the 3.0 defaults compiled in.
    pub fn check_faithful(&self, env: &EnvChange, scratch: &Path) -> Result<Faithful, Error> {
        let mut alone = isolated(scratch)?;
        alone.remove("GIT_EXEC_PATH");
        let ((found, seen), removals) = both(
            || {
                both(
                    || self.observe(&alone, &scratch.join("alone")),
                    || self.settings(env, scratch, "actual"),
                )
            },
            || self.lacks_removed_commands(&alone),
        );
        let (found, seen, removals) = (found?, seen?, removals?);
        let mut effects = self.pins(
            Aspect::ALL
                .into_iter()
                .filter(|a| found.value(*a) == a.value()),
            env,
            &seen,
            scratch,
        )?;
        for (i, aspect) in Aspect::ALL.into_iter().enumerate() {
            let got = found.value(aspect);
            if got != aspect.value() {
                effects.insert(i, (aspect, Effect::Missing(got.to_string())));
            }
        }
        Ok(Faithful {
            effects,
            removals,
            seen,
        })
    }

    /// Whether commands removed by Git 3.0 are gone.
    pub fn lacks_removed_commands(&self, env: &EnvChange) -> Result<bool, Error> {
        // A Git that has the command prints its usage.
        let out = self.run(env, &["whatchanged", "-h"])?;
        Ok(String::from_utf8_lossy(&out.stderr).contains("is not a git command"))
    }

    /// Create a repository and a bare one in `dir` without any option that
    /// sets a format, and look at them.
    fn observe(&self, env: &EnvChange, dir: &Path) -> Result<Observed, Error> {
        std::fs::create_dir(dir)
            .map_err(|e| fail(format!("cannot create {}: {e}", dir.display())))?;
        let (repo, bare) = both(
            || self.observe_repo(env, &dir.join("repo")),
            || self.observe_bare(env, &dir.join("bare.git")),
        );
        let [hash, refs, branch] = repo?;
        Ok(Observed([hash, refs, branch, bare?]))
    }

    fn init(&self, env: &EnvChange, args: &[&str], path: &Path) -> Result<(), Error> {
        let args = words(&[&["init", "-q", "--template="], args].concat(), path, &[]);
        let out = self.run(env, &args)?;
        if out.status.success() {
            return Ok(());
        }
        Err(fail(format!(
            "the check failed: `git init` in a scratch directory says: {}. The command was not run",
            first_line(&out.stderr)
        )))
    }

    /// Object format, ref format and first branch of a new repository.
    fn observe_repo(&self, env: &EnvChange, repo: &Path) -> Result<[String; 3], Error> {
        self.init(env, &[], repo)?;
        let ask = |args: &[&str]| -> Result<Vec<String>, Error> {
            let out = self.run(env, &words(&["-C"], repo, args))?;
            let lines = String::from_utf8_lossy(&out.stdout);
            Ok(lines.lines().map(|l| l.trim_end().to_string()).collect())
        };
        // One line each; `rev-parse` repeats an option it does not know.
        let (formats, branch) = both(
            || ask(&["rev-parse", "--show-object-format", "--show-ref-format"]),
            || ask(&["symbolic-ref", "--short", "HEAD"]),
        );
        let formats = formats?;
        let format = |i: usize, old: &str| match formats.get(i) {
            Some(v) if !v.starts_with("--") => v.clone(),
            _ => old.to_string(),
        };
        Ok([
            format(0, "sha1"),
            format(1, "files"),
            branch?.first().cloned().unwrap_or_default(),
        ])
    }

    /// `safe.bareRepository`, as it works in a new bare repository.
    fn observe_bare(&self, env: &EnvChange, bare: &Path) -> Result<String, Error> {
        self.init(env, &["--bare"], bare)?;
        let out = self.run(env, &words(&["-C"], bare, &["rev-parse", "--git-dir"]))?;
        let refused = !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("safe.bareRepository");
        // Refused only because Git had to find the repository by itself.
        let readable = if refused {
            let mut git_dir = OsString::from("--git-dir=");
            git_dir.push(bare);
            self.run(env, &[git_dir, "rev-parse".into(), "--git-dir".into()])?
                .status
                .success()
        } else {
            out.status.success()
        };
        if !readable {
            return Err(fail(format!(
                "the check failed: Git cannot read a scratch repository: {}. The command was not run",
                first_line(&out.stderr)
            )));
        }
        Ok(if refused { "explicit" } else { "all" }.into())
    }
}

fn words(before: &[&str], path: &Path, after: &[&str]) -> Vec<OsString> {
    let mut all: Vec<OsString> = before.iter().map(Into::into).collect();
    all.push(path.into());
    all.extend(after.iter().map(OsString::from));
    all
}

/// Two checks at the same time: starting Git is slow on Windows.
fn both<A: Send, B>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B) -> (A, B) {
    std::thread::scope(|s| {
        let a = s.spawn(a);
        let b = b();
        let a = a.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
        (a, b)
    })
}

/// `env` without the variables that name a repository.
fn outside(env: &EnvChange) -> EnvChange {
    let mut env = env.clone();
    for var in REPO_VARS {
        env.remove(var);
    }
    env
}

/// Values in the order of [`Aspect::ALL`].
#[derive(Debug, PartialEq, Eq)]
pub struct Observed([String; 4]);

impl Observed {
    pub fn describe(&self) -> String {
        let [hash, refs, branch, bare] = &self.0;
        text::one_line(&format!(
            "object format {hash}, ref format {refs}, first branch {branch}, safe.bareRepository {bare}"
        ))
    }

    fn value(&self, aspect: Aspect) -> &str {
        &self.0[aspect as usize]
    }
}

fn first_line(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.lines().next().unwrap_or_default().trim_end().to_string()
}

/// The output of `echo <path>`.
fn path_from(mut out: Vec<u8>) -> Option<PathBuf> {
    while out.last().is_some_and(|b| matches!(b, b'\n' | b'\r')) {
        out.pop();
    }
    #[cfg(unix)]
    let path = PathBuf::from(<OsString as std::os::unix::ffi::OsStringExt>::from_vec(out));
    #[cfg(not(unix))]
    let path = PathBuf::from(String::from_utf8(out).ok()?);
    Some(path)
}
