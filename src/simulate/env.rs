//! Environment builder (arch §8.1): emulate a compiled-in default, which ranks
//! below every config scope, so that the pins of the scripts still win.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Aspect, fail};
use crate::Error;
use crate::version::{Feature, GitVersion};

/// Changes to the environment of a child process.
#[derive(Debug, Clone, Default)]
pub struct EnvChange(Vec<(String, Option<OsString>)>);

impl EnvChange {
    pub fn set(&mut self, name: &str, value: impl Into<OsString>) {
        self.0.push((name.into(), Some(value.into())));
    }

    pub fn remove(&mut self, name: &str) {
        self.0.push((name.into(), None));
    }

    pub fn apply(&self, cmd: &mut Command) {
        for (name, value) in &self.0 {
            match value {
                Some(v) => cmd.env(name, v),
                None => cmd.env_remove(name),
            };
        }
    }

    /// The variables it sets.
    pub fn sets(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.0
            .iter()
            .filter_map(|(n, v)| Some((n.as_str(), v.as_deref()?)))
    }

    /// The value the child sees.
    pub fn get(&self, name: &str) -> Option<OsString> {
        match self.0.iter().rev().find(|(n, _)| n == name) {
            Some((_, value)) => value.clone(),
            None => std::env::var_os(name),
        }
    }

    pub fn removes(&self, name: &str) -> bool {
        self.0.iter().any(|(n, v)| n == name && v.is_none())
    }
}

/// How the new default gets into Git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mechanism {
    /// A key in the system-scope file: exact.
    File,
    /// This variable, which also beats config and `-c`: approximate.
    Env(&'static str),
    /// Not possible, with the reason.
    Unavailable(String),
}

impl Aspect {
    /// Config keys, both generations where Git 2.98 renamed one. A Git
    /// ignores the name it does not know.
    pub(super) fn keys(self) -> &'static [&'static str] {
        match self {
            Aspect::Sha256 => &["init.defaultObjectFormat"],
            Aspect::Reftable => &["init.defaultRefFormat", "init.defaultRefStorageFormat"],
            Aspect::Main => &["init.defaultBranch"],
            Aspect::Bare => &["safe.bareRepository"],
        }
    }

    /// The value in Git 3.0.
    pub(super) fn value(self) -> &'static str {
        match self {
            Aspect::Sha256 => "sha256",
            Aspect::Reftable => "reftable",
            Aspect::Main => "main",
            Aspect::Bare => "explicit",
        }
    }

    /// Variables that beat the config, strongest first.
    pub(super) fn vars(self) -> &'static [&'static str] {
        match self {
            Aspect::Sha256 => &["GIT_DEFAULT_HASH"],
            Aspect::Reftable => &[
                "GIT_REF_STORAGE_FORMAT",
                "GIT_REFERENCE_BACKEND",
                "GIT_DEFAULT_REF_STORAGE_FORMAT",
                "GIT_DEFAULT_REF_FORMAT",
            ],
            Aspect::Main => &["GIT_TEST_DEFAULT_INITIAL_BRANCH_NAME"],
            Aspect::Bare => &[],
        }
    }

    /// The feature that reads the config key.
    fn config_feature(self) -> Feature {
        match self {
            Aspect::Sha256 => Feature::InitDefaultObjectFormatConfig,
            Aspect::Reftable => Feature::InitDefaultRefFormatConfig,
            Aspect::Main => Feature::InitDefaultBranchConfig,
            Aspect::Bare => Feature::SafeBareRepository,
        }
    }

    /// The variable for older Git, and the first Git where it works. The old
    /// name of the ref format works on every Git, and a script that sets the
    /// new name still wins over it.
    fn fallback(self) -> Option<(&'static str, GitVersion)> {
        match self {
            Aspect::Sha256 => Some(("GIT_DEFAULT_HASH", Feature::InitObjectFormat.min_git())),
            Aspect::Reftable => {
                Some(("GIT_DEFAULT_REF_FORMAT", Feature::ReftableBackend.min_git()))
            }
            Aspect::Main | Aspect::Bare => None,
        }
    }

    fn mechanism(self, git: GitVersion, nosystem: bool) -> Mechanism {
        let floor = self
            .config_feature()
            .min_git()
            .max(Feature::GitConfigSystem.min_git());
        if git >= floor && !nosystem {
            return Mechanism::File;
        }
        match self.fallback() {
            Some((var, min)) if git >= min => Mechanism::Env(var),
            Some((_, min)) => Mechanism::Unavailable(needs(min, git)),
            None if git < floor => Mechanism::Unavailable(needs(floor, git)),
            None => Mechanism::Unavailable(
                "GIT_CONFIG_NOSYSTEM is set, and no environment variable sets this default".into(),
            ),
        }
    }
}

fn needs(min: GitVersion, have: GitVersion) -> String {
    format!(
        "needs Git {}.{} or later, this is {have}",
        min.major, min.minor
    )
}

/// What to simulate, and how, on one Git.
#[derive(Debug)]
pub struct Plan(Vec<(Aspect, Mechanism)>);

/// The environments of the self-check and of the command.
#[derive(Debug)]
pub struct Environments {
    /// Only the injected defaults: no user or machine settings.
    pub isolated: EnvChange,
    /// What the command gets, on top of the environment of this process.
    pub actual: EnvChange,
}

const SYSTEM: &str = "GIT_CONFIG_SYSTEM";
pub const NOSYSTEM: &str = "GIT_CONFIG_NOSYSTEM";
/// First line of the config files.
const HEADER: &[u8] = b"# Defaults of Git 3.0, written by `git3-audit simulate`.";

impl Plan {
    pub fn new(wanted: &[Aspect], git: GitVersion, nosystem: bool) -> Plan {
        Plan(
            wanted
                .iter()
                .map(|a| (*a, a.mechanism(git, nosystem)))
                .collect(),
        )
    }

    pub fn mechanism(&self, aspect: Aspect) -> Option<&Mechanism> {
        self.0.iter().find(|(a, _)| *a == aspect).map(|(_, m)| m)
    }

    pub fn simulated(&self) -> impl Iterator<Item = Aspect> {
        self.0
            .iter()
            .filter(|(_, m)| !matches!(m, Mechanism::Unavailable(_)))
            .map(|(a, _)| *a)
    }

    pub fn unavailable(&self) -> impl Iterator<Item = (Aspect, &str)> {
        self.0.iter().filter_map(|(a, m)| match m {
            Mechanism::Unavailable(why) => Some((*a, why.as_str())),
            _ => None,
        })
    }

    pub fn uses_file(&self) -> bool {
        self.0.iter().any(|(_, m)| *m == Mechanism::File)
    }

    /// Text of the system-scope file: the defaults first, so that the original
    /// system config, included after them, overrides them.
    fn config(&self, original: Option<&Path>) -> Vec<u8> {
        let mut out = [HEADER, b"\n"].concat();
        for (aspect, _) in self.0.iter().filter(|(_, m)| *m == Mechanism::File) {
            for key in aspect.keys() {
                let (section, name) = key.split_once('.').expect("keys have a section");
                out.extend(format!("[{section}]\n\t{name} = {}\n", aspect.value()).bytes());
            }
        }
        if let Some(path) = original {
            out.extend(b"[include]\n\tpath = \"");
            for b in path.as_os_str().as_encoded_bytes() {
                match b {
                    b'"' | b'\\' => out.extend([b'\\', *b]),
                    b'\n' => out.extend(b"\\n"),
                    b => out.push(*b),
                }
            }
            out.extend(b"\"\n");
        }
        out
    }

    /// Write the files and build both environments. The command's file goes to
    /// `files`, everything else to `dir`.
    pub fn build(
        &self,
        dir: &Path,
        files: &Path,
        original: Option<&Path>,
    ) -> Result<Environments, Error> {
        let mut isolated = isolated(dir)?;
        let mut actual = EnvChange::default();
        if self.uses_file() {
            // Always absolute: Git reads a relative path from its own directory.
            let original = original.map(std::path::absolute).transpose();
            let original = original.map_err(|e| fail(format!("{SYSTEM}: {e}")))?;
            let bare = write(dir, "defaults.gitconfig", &self.config(None))?;
            let full = write(files, "system.gitconfig", &self.config(original.as_deref()))?;
            isolated.remove(NOSYSTEM);
            isolated.set(SYSTEM, bare);
            actual.set(SYSTEM, full);
        }
        for (aspect, mechanism) in &self.0 {
            if let Mechanism::Env(var) = mechanism {
                isolated.set(var, aspect.value());
                // A value the user has set is a pin.
                if aspect.vars().iter().all(|v| std::env::var_os(v).is_none()) {
                    actual.set(var, aspect.value());
                }
            }
        }
        Ok(Environments { isolated, actual })
    }
}

/// No settings from the user, the machine or the calling process.
pub fn isolated(dir: &Path) -> Result<EnvChange, Error> {
    let home = dir.join("home");
    std::fs::create_dir_all(&home)
        .map_err(|e| fail(format!("cannot create {}: {e}", home.display())))?;
    let mut env = EnvChange::default();
    for (name, _) in std::env::vars_os() {
        // GIT_EXEC_PATH says where a relocated Git finds its own programs.
        if let Some(name) = name.to_str()
            && name.starts_with("GIT_")
            && name != "GIT_EXEC_PATH"
        {
            env.remove(name);
        }
    }
    env.set("GIT_CONFIG_GLOBAL", write(&home, ".gitconfig", b"")?);
    // Git before 2.32 does not know GIT_CONFIG_GLOBAL.
    env.set("HOME", &home);
    env.set("XDG_CONFIG_HOME", &home);
    env.set(NOSYSTEM, "1");
    Ok(env)
}

/// Write a file and return its path as Git and MSYS programs like it.
fn write(dir: &Path, name: &str, text: &[u8]) -> Result<OsString, Error> {
    let path = dir.join(name);
    std::fs::write(&path, text)
        .map_err(|e| fail(format!("cannot write {}: {e}", path.display())))?;
    Ok(match path.to_str() {
        Some(p) if cfg!(windows) => p.replace('\\', "/").into(),
        _ => path.into(),
    })
}

/// Whether `GIT_CONFIG_NOSYSTEM` has a true value, read as Git reads it.
pub fn nosystem(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| {
        let v = v.to_string_lossy().to_ascii_lowercase();
        !matches!(v.as_str(), "" | "false" | "no" | "off") && v.trim().parse() != Ok(0i64)
    })
}

/// Whether an earlier `simulate` has written this file.
pub fn is_ours(path: &Path) -> bool {
    use std::io::Read as _;
    let mut start = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(HEADER.len() as u64).read_to_end(&mut start))
        .is_ok()
        && start == HEADER
}

/// The usual ways to say "no system config".
pub fn is_null(path: &Path) -> bool {
    path.as_os_str().is_empty()
        || path == Path::new("/dev/null")
        || (cfg!(windows) && path.as_os_str().eq_ignore_ascii_case("nul"))
}

/// Faithful mode: the folder of `bin` first on `PATH`.
pub fn git_first(bin: &Path) -> Result<EnvChange, Error> {
    let dir = bin.parent().map(PathBuf::from).unwrap_or_default();
    let old = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&old)))
        .map_err(|e| fail(format!("cannot put {} on PATH: {e}", bin.display())))?;
    let mut env = EnvChange::default();
    env.set("PATH", path);
    env.remove("GIT_EXEC_PATH");
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mechanisms(git: &str, nosystem: bool) -> [Mechanism; 4] {
        let git = git.parse().unwrap();
        Aspect::ALL.map(|a| a.mechanism(git, nosystem))
    }

    fn kinds(git: &str, nosystem: bool) -> String {
        mechanisms(git, nosystem)
            .iter()
            .map(|m| match m {
                Mechanism::File => 'F',
                Mechanism::Env(_) => 'E',
                Mechanism::Unavailable(_) => '-',
            })
            .collect()
    }

    #[test]
    fn version_gates() {
        // sha256, reftable, main, bare
        for (git, want) in [
            ("2.25", "----"),
            ("2.26.9", "----"),
            ("2.27", "E---"),
            ("2.31.8", "E---"),
            ("2.32", "E-F-"),
            ("2.37", "E-F-"),
            ("2.38", "E-FF"),
            ("2.44", "E-FF"),
            ("2.45", "EEFF"),
            ("2.46.4", "EEFF"),
            ("2.47", "FFFF"),
            ("2.98", "FFFF"),
            ("3.0", "FFFF"),
        ] {
            assert_eq!(kinds(git, false), want, "{git}");
        }
        assert_eq!(kinds("2.55", true), "EE--");
        assert_eq!(kinds("2.44", true), "E---");
    }

    #[test]
    fn reasons_name_the_cause() {
        let why = |m: &Mechanism| match m {
            Mechanism::Unavailable(w) => w.clone(),
            m => panic!("{m:?}"),
        };
        let m = mechanisms("2.31.1", false);
        assert_eq!(why(&m[1]), "needs Git 2.45 or later, this is 2.31.1");
        assert_eq!(why(&m[2]), "needs Git 2.32 or later, this is 2.31.1");
        assert_eq!(why(&m[3]), "needs Git 2.38 or later, this is 2.31.1");
        assert!(why(&mechanisms("2.55", true)[2]).contains("GIT_CONFIG_NOSYSTEM"));
    }

    #[test]
    fn config_has_both_names_and_the_include_last() {
        let plan = Plan::new(&Aspect::ALL, "2.55".parse().unwrap(), false);
        let text = String::from_utf8(plan.config(Some(Path::new("/a b/\"x\"\\y")))).unwrap();
        for line in [
            "defaultObjectFormat = sha256",
            "defaultRefFormat = reftable",
            "defaultRefStorageFormat = reftable",
            "defaultBranch = main",
            "bareRepository = explicit",
        ] {
            assert!(text.contains(line), "{text}");
        }
        assert!(
            text.ends_with("[include]\n\tpath = \"/a b/\\\"x\\\"\\\\y\"\n"),
            "{text}"
        );
        let plan = Plan::new(&[Aspect::Main], "2.55".parse().unwrap(), false);
        let text = String::from_utf8(plan.config(None)).unwrap();
        assert!(text.contains("main") && !text.contains("sha256") && !text.contains("include"));
    }

    #[test]
    fn nosystem_is_read_as_git_does() {
        let on = |s: &str| nosystem(Some(OsStr::new(s)));
        assert!(on("1") && on("true") && on("YES") && on("on") && on("2"));
        assert!(!on("0") && !on("") && !on("false") && !on("No") && !on("off"));
        assert!(!nosystem(None));
    }
}
