//! `git3-audit simulate` with the installed Git. Every test has its own home,
//! system config and temporary directory, so the real settings are not used.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PINS: &str = "[init]\n\tdefaultObjectFormat = sha1\n\tdefaultRefFormat = files\n\tdefaultRefStorageFormat = files\n\tdefaultBranch = trunk\n[safe]\n\tbareRepository = all\n";

struct Sandbox {
    dir: tempfile::TempDir,
    env: Vec<(String, String)>,
}

/// What `git init` made: hash, ref format, first branch.
type Made = (String, String, String);

fn made(hash: &str, refs: &str, branch: &str) -> Made {
    (hash.into(), refs.into(), branch.into())
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The version of the installed Git, as `major * 1000 + minor`.
fn installed() -> u32 {
    let out = Command::new("git").arg("version").output().unwrap();
    let v: git3_audit::version::GitVersion = text(&out.stdout).parse().unwrap();
    u32::from(v.major) * 1000 + u32::from(v.minor)
}

/// Whether the installed Git can simulate everything exactly.
fn modern() -> bool {
    let ok = installed() >= 2047;
    if !ok {
        eprintln!("skipped: needs Git 2.47");
    }
    ok
}

impl Sandbox {
    fn new() -> Sandbox {
        let dir = tempfile::Builder::new()
            .prefix("simulate test ")
            .tempdir()
            .unwrap();
        for d in ["home", "tmp dir", "work"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        let s = Sandbox {
            dir,
            env: Vec::new(),
        };
        s.write("home/.gitconfig", "");
        s.write("machine config", "[user]\n\tname = machine\n");
        s
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn env(mut self, name: &str, value: &str) -> Sandbox {
        self.env.push((name.into(), value.into()));
        self
    }

    fn isolate(&self, cmd: &mut Command) {
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(name);
            }
        }
        cmd.env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("home"))
            .env("GIT_CONFIG_GLOBAL", self.path("home/.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", self.path("machine config"))
            .env("GIT_CEILING_DIRECTORIES", self.dir.path())
            .current_dir(self.path("work"));
        for tmp in ["TMPDIR", "TEMP", "TMP"] {
            cmd.env(tmp, self.path("tmp dir"));
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin!("git3-audit"));
        self.isolate(&mut cmd);
        cmd.arg("simulate").args(args);
        for (name, value) in &self.env {
            cmd.env(name, value);
        }
        cmd
    }

    fn simulate(&self, args: &[&str]) -> Output {
        let out = self.command(args).output().unwrap();
        self.assert_no_leftovers();
        out
    }

    fn assert_no_leftovers(&self) {
        let left: Vec<_> = std::fs::read_dir(self.path("tmp dir"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            // PowerShell on macOS and Linux keeps this folder of its own there.
            .filter(|name| name != ".dotnet")
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// Git without the simulation, to look at the results.
    fn git(&self, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        self.isolate(&mut cmd);
        let out = cmd.args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
        text(&out.stdout).trim().to_string()
    }

    fn look(&self, repo: &str) -> Made {
        let ask = |arg| self.git(&["-C", repo, "rev-parse", arg]);
        (
            ask("--show-object-format"),
            ask("--show-ref-format"),
            self.git(&["-C", repo, "symbolic-ref", "--short", "HEAD"]),
        )
    }

    /// `simulate <options> -- git <args> repo`, then look at the repository.
    fn init(&self, options: &[&str], args: &[&str]) -> (Made, String) {
        let all = [options, &["--", "git"], args, &["repo"]].concat();
        let out = self.simulate(&all);
        let err = text(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{err}");
        assert_eq!(text(&out.stdout), "");
        let made = self.look("repo");
        std::fs::remove_dir_all(self.path("work/repo")).unwrap();
        (made, err)
    }

    /// Put a `git` first on `PATH` that changes the real one: `version` prints
    /// `version`, and `var` is unset before every other call.
    fn shim(self, version: &str, unset: &str) -> Sandbox {
        let path = std::env::var_os("PATH").unwrap();
        let real = std::env::split_paths(&path)
            .map(|d| d.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
            .find(|p| p.is_file())
            .unwrap();
        let real = real.display();
        std::fs::create_dir(self.path("shim")).unwrap();
        if cfg!(windows) {
            self.write(
                "shim/git.cmd",
                &format!(
                    "@echo off\r\nif \"%~1\"==\"version\" (\r\n  echo git version {version}\r\n  exit /b 0\r\n)\r\nset \"{unset}=\"\r\n\"{real}\" %*\r\n"
                ),
            );
        } else {
            self.write(
                "shim/git",
                &format!(
                    "#!/bin/sh\nif [ \"$1\" = version ]; then echo 'git version {version}'; exit; fi\nunset {unset}\nexec '{real}' \"$@\"\n"
                ),
            );
            make_executable(&self.path("shim/git"));
        }
        let dirs = std::iter::once(self.path("shim")).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(dirs).unwrap();
        self.env("PATH", path.to_str().unwrap())
    }
}

fn make_executable(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn every_default_applies() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha256", "reftable", "main"));
    for part in [
        "\n  sha256 ",
        "\n  reftable ",
        "\n  main ",
        "\n  bare ",
        "not covered: what Git 3.0 removes",
        "env -i",
        "running: git init -q repo",
    ] {
        assert!(err.contains(part), "{part}: {err}");
    }
    assert!(
        !err.contains("approximate") && !err.contains("no effect"),
        "{err}"
    );

    s.git(&["init", "-q", "--bare", "b.git"]);
    let out = s.simulate(&["--", "git", "-C", "b.git", "rev-parse", "--git-dir"]);
    assert_eq!(out.status.code(), Some(128));
    assert!(text(&out.stderr).contains("safe.bareRepository"));
    let out = s.simulate(&["--", "git", "--git-dir=b.git", "rev-parse", "--git-dir"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(&out.stdout).trim(), "b.git");
}

#[test]
fn only_and_without() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    s.write("home/.gitconfig", "[init]\n\tdefaultBranch = trunk\n");
    let init = &["init", "-q"];
    let (got, err) = s.init(&["--only", "sha256"], init);
    assert_eq!(got, made("sha256", "files", "trunk"));
    assert!(
        err.contains("left out on request: reftable, main, bare"),
        "{err}"
    );
    let (got, _) = s.init(&["--only", "reftable"], init);
    assert_eq!(got, made("sha1", "reftable", "trunk"));
    let (got, _) = s.init(&["--without", "sha256,bare"], init);
    assert_eq!(got, made("sha1", "reftable", "trunk"));
    s.write("home/.gitconfig", "");
    let (got, _) = s.init(&["--only", "main"], init);
    assert_eq!(got, made("sha1", "files", "main"));
}

#[test]
fn only_and_without_bare() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    s.git(&["init", "-q", "--bare", "b.git"]);
    let cmd = ["--", "git", "-C", "b.git", "rev-parse"];
    let status = |options: &[&str]| s.simulate(&[options, &cmd].concat()).status.code();
    assert_eq!(status(&["--only", "bare"]), Some(128));
    assert_eq!(status(&["--without", "bare"]), Some(0));
    let out = s.simulate(&["--without", "sha256,reftable,main,bare", "--", "git"]);
    assert_eq!(out.status.code(), Some(125));
}

#[test]
fn pins_on_the_command_line_win() {
    if !modern() {
        return;
    }
    let pinned = made("sha1", "files", "trunk");
    let s = Sandbox::new();
    let flags = [
        "init",
        "-q",
        "--object-format=sha1",
        "--ref-format=files",
        "-b",
        "trunk",
    ];
    assert_eq!(s.init(&[], &flags).0, pinned);
    let dash_c = [
        "-c",
        "init.defaultObjectFormat=sha1",
        "-c",
        "init.defaultRefFormat=files",
        "-c",
        "init.defaultRefStorageFormat=files",
        "-c",
        "init.defaultBranch=trunk",
        "init",
        "-q",
    ];
    assert_eq!(s.init(&[], &dash_c).0, pinned);
}

#[test]
fn pins_in_global_and_system_config_win() {
    if !modern() {
        return;
    }
    let pinned = made("sha1", "files", "trunk");
    let s = Sandbox::new();
    // Also reported, with the file.
    s.write("home/.gitconfig", PINS);
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, pinned);
    assert_eq!(err.matches("no effect by default").count(), 4, "{err}");
    assert!(err.contains("home/.gitconfig sets trunk"), "{err}");
    s.git(&["init", "-q", "--bare", "b.git"]);
    let out = s.simulate(&["--", "git", "-C", "b.git", "rev-parse"]);
    assert_eq!(out.status.code(), Some(0));
    s.write("home/.gitconfig", "");

    // The machine's own system config.
    s.write("machine config", PINS);
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, pinned);
    assert!(err.contains("machine config sets sha1"), "{err}");
    s.write("machine config", "");
}

#[test]
fn repository_config_wins() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    // `git init` does not read the one around the
    // new repository, on any Git, so it is not named as the cause either.
    s.git(&["init", "-q", "."]);
    s.git(&["config", "init.defaultBranch", "local"]);
    let out = s.simulate(&["--", "git", "config", "--get", "init.defaultBranch"]);
    assert_eq!(text(&out.stdout).trim(), "local");
    let out = s.simulate(&["--", "git", "rev-parse", "--show-object-format"]);
    assert_eq!(text(&out.stdout).trim(), "sha1");
    s.write("home/.gitconfig", "[init]\n\tdefaultBranch = trunk\n");
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha256", "reftable", "trunk"));
    assert!(err.contains("home/.gitconfig sets trunk"), "{err}");
}

#[test]
fn pins_in_the_environment_win() {
    if !modern() {
        return;
    }
    let s = Sandbox::new()
        .env("GIT_DEFAULT_HASH", "sha1")
        .env("GIT_DEFAULT_REF_FORMAT", "files")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "init.defaultBranch")
        .env("GIT_CONFIG_VALUE_0", "trunk");
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha1", "files", "trunk"));
    assert!(
        err.contains("the variable GIT_DEFAULT_HASH sets sha1"),
        "{err}"
    );
    assert!(err.contains("GIT_CONFIG_COUNT"), "{err}");
}

#[test]
fn machine_settings_stay() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    s.write("part", "[user]\n\temail = part@example.com\n");
    s.write(
        "machine config",
        "[user]\n\tname = machine\n[include]\n\tpath = part\n",
    );
    for (key, want) in [("user.name", "machine"), ("user.email", "part@example.com")] {
        let out = s.simulate(&["--", "git", "config", "--get", key]);
        assert_eq!(text(&out.stdout).trim(), want, "{}", text(&out.stderr));
    }
}

#[test]
fn system_config_from_a_variable() {
    if !modern() {
        return;
    }
    // A relative path, and none at all.
    let cases = [
        ("../machine config", Some(0)),
        ("/dev/null", Some(1)),
        ("", Some(1)),
    ];
    std::thread::scope(|scope| {
        for (value, want) in cases {
            scope.spawn(move || {
                let s = Sandbox::new().env("GIT_CONFIG_SYSTEM", value);
                let out = s.simulate(&["--", "git", "config", "--get", "user.name"]);
                assert_eq!(out.status.code(), want, "{value:?}: {}", text(&out.stderr));
                assert_eq!(
                    s.init(&[], &["init", "-q"]).0,
                    made("sha256", "reftable", "main")
                );
            });
        }
    });
}

#[test]
fn finds_the_system_config_of_the_installed_git() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    let mut cmd = s.command(&["--", "git", "config", "--includes", "--system", "--list"]);
    let got = cmd.env_remove("GIT_CONFIG_SYSTEM").output().unwrap();
    assert_eq!(got.status.code(), Some(0), "{}", text(&got.stderr));
    let mut cmd = Command::new("git");
    s.isolate(&mut cmd);
    let real = cmd
        .env_remove("GIT_CONFIG_SYSTEM")
        .args(["config", "--includes", "--system", "--list"])
        .output()
        .unwrap();
    let got = text(&got.stdout);
    assert!(got.contains("safe.barerepository=explicit"), "{got}");
    for line in text(&real.stdout).lines() {
        assert!(got.contains(line), "{line} is lost");
    }
}

#[test]
fn nosystem_falls_back_to_variables() {
    if !modern() {
        return;
    }
    let s = Sandbox::new().env("GIT_CONFIG_NOSYSTEM", "1");
    s.write("home/.gitconfig", "[init]\n\tdefaultBranch = trunk\n");
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha256", "reftable", "trunk"));
    assert!(
        err.contains("warning: simulate: GIT_CONFIG_NOSYSTEM is set"),
        "{err}"
    );
    assert_eq!(err.matches("approximate:").count(), 2, "{err}");
    assert_eq!(
        err.matches("NOT simulated: GIT_CONFIG_NOSYSTEM").count(),
        2,
        "{err}"
    );
    let out = s.simulate(&["--only", "bare", "--", "git", "init", "-q", "x"]);
    assert_eq!(out.status.code(), Some(125));
    assert!(!s.path("work/x").exists());

    // A variable of the user is a pin here too.
    let s = Sandbox::new()
        .env("GIT_CONFIG_NOSYSTEM", "true")
        .env("GIT_DEFAULT_HASH", "sha1");
    s.write("home/.gitconfig", "[init]\n\tdefaultBranch = trunk\n");
    assert_eq!(
        s.init(&[], &["init", "-q"]).0,
        made("sha1", "reftable", "trunk")
    );

    let s = Sandbox::new().env("GIT_CONFIG_NOSYSTEM", "0");
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha256", "reftable", "main"));
    assert!(!err.contains("warning"), "{err}");
}

#[test]
fn older_git_by_version() {
    if !modern() {
        return;
    }
    let s = Sandbox::new().shim("2.46.2", "NOTHING");
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha256", "reftable", "main"));
    assert!(err.contains("Git 2.46.2 ("), "{err}");
    assert_eq!(err.matches("approximate:").count(), 2, "{err}");

    let s = Sandbox::new().shim("2.40.0", "NOTHING");
    let (got, err) = s.init(&[], &["init", "-q"]);
    assert_eq!(got, made("sha256", "files", "main"));
    assert!(
        err.contains("reftable  NOT simulated: needs Git 2.45 or later, this is 2.40.0"),
        "{err}"
    );
    let out = s.simulate(&["--only", "reftable,main", "--", "git", "init", "-q", "x"]);
    assert_eq!(out.status.code(), Some(125));
    assert!(text(&out.stderr).contains("cannot simulate reftable: needs Git 2.45"));

    let s = Sandbox::new().shim("2.25.1", "NOTHING");
    let out = s.simulate(&["--", "git", "init", "-q", "x"]);
    assert_eq!(out.status.code(), Some(125));
    assert!(!s.path("work/x").exists());
}

#[test]
fn refuses_when_a_default_does_not_take_effect() {
    if !modern() {
        return;
    }
    // Says it is new, but ignores the file.
    let s = Sandbox::new().shim("2.55.0", "GIT_CONFIG_SYSTEM");
    let out = s.simulate(&["--", "git", "init", "-q", "x"]);
    let err = text(&out.stderr);
    assert_eq!(out.status.code(), Some(125), "{err}");
    assert!(err.contains("sha256 did not take effect"), "{err}");
    assert!(!s.path("work/x").exists());
}

#[test]
fn faithful_mode_checks_the_git_and_injects_nothing() {
    if !modern() || installed() >= 3000 {
        return;
    }
    let find = |s: &Sandbox| {
        let name = if cfg!(windows) { "git.cmd" } else { "git" };
        s.path("shim").join(name).to_str().unwrap().to_string()
    };
    let s = Sandbox::new().shim("2.55.0", "NOTHING");
    let bin = find(&s);
    let (got, err) = {
        let out = s.simulate(&["--git", &bin, "--", "git", "init", "-q", "repo"]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        (s.look("repo"), text(&out.stderr))
    };
    assert_eq!((got.0.as_str(), got.1.as_str()), ("sha1", "files"));
    assert!(
        err.contains("does not have the defaults of Git 3.0"),
        "{err}"
    );
    assert!(
        err.contains("NOT the 3.0 default: this Git uses sha1"),
        "{err}"
    );

    let status = |args: &[&str]| s.simulate(args).status.code();
    assert_eq!(status(&["--git", "nope/git", "--", "git"]), Some(125));
    assert_eq!(
        status(&["--git", &bin, "--only", "main", "--", "git"]),
        Some(125)
    );
    let other = s.path("shim/other.cmd");
    std::fs::copy(&bin, &other).unwrap();
    let out = s.simulate(&["--git", other.to_str().unwrap(), "--", "git"]);
    assert_eq!(out.status.code(), Some(125));
    assert!(text(&out.stderr).contains("must be named git"));
}

#[test]
fn faithful_mode_puts_the_git_first_on_path() {
    if !modern() {
        return;
    }
    let s = Sandbox::new().shim("2.99.7", "NOTHING");
    let bin = s
        .path("shim")
        .join(if cfg!(windows) { "git.cmd" } else { "git" });
    // The shim is not on PATH here, only named by --git.
    let mut cmd = s.command(&["--git", bin.to_str().unwrap(), "--", "git", "version"]);
    let out = cmd
        .env("PATH", std::env::var_os("PATH").unwrap())
        .output()
        .unwrap();
    assert_eq!(
        text(&out.stdout).trim(),
        "git version 2.99.7",
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn passes_stdio_and_status() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    let out = s.simulate(&["--", "git", "-c", "alias.x=!exit 7", "x"]);
    assert_eq!(out.status.code(), Some(7));

    let mut cmd = assert_cmd::Command::from_std(s.command(&["--", "git", "stripspace"]));
    cmd.write_stdin("a  \n\n\n").assert().code(0).stdout("a\n");
}

#[test]
fn tool_errors() {
    let s = Sandbox::new();
    let run = |args: &[&str]| {
        let out = s.simulate(args);
        (out.status.code(), text(&out.stderr))
    };
    // Usage errors are not mistaken for the status of the command.
    assert_eq!(run(&[]).0, Some(125));
    assert_eq!(run(&["git", "version"]).0, Some(125));
    assert_eq!(run(&["--only", "sha1", "--", "git"]).0, Some(125));
    assert_eq!(run(&["--help"]).0, Some(0));
    if !modern() {
        return;
    }
    let (status, err) = run(&["--", "no-such-command-here"]);
    assert_eq!(status, Some(127));
    assert!(
        err.contains("command not found: no-such-command-here"),
        "{err}"
    );
    assert_eq!(run(&["--", "./no such file"]).0, Some(127));
    s.write("work/plain.txt", "text");
    let (status, err) = run(&["--", "./plain.txt"]);
    assert_eq!(status, Some(126), "{err}");
    assert_eq!(run(&["--", "./"]).0, Some(126 + i32::from(cfg!(windows))));

    let s = Sandbox::new().env("PATH", s.path("home").to_str().unwrap());
    let out = s.simulate(&["--", "git"]);
    assert_eq!(out.status.code(), Some(125));
    assert!(text(&out.stderr).contains("no git on PATH"));
}

#[cfg(windows)]
#[test]
fn batch_files_and_wide_statuses() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    s.write(
        "work/run me.cmd",
        "@echo off\r\necho [%1] [%2] [%3]\r\ngit init -q made\r\nexit /b 5\r\n",
    );
    let args = ["a b", "x&echo injected", "%OS%"];
    for name in ["./run me", r".\run me.cmd"] {
        let out = s.simulate(&[&["--", name], &args[..]].concat());
        assert_eq!(out.status.code(), Some(5), "{}", text(&out.stderr));
        assert_eq!(
            text(&out.stdout).trim(),
            r#"["a b"] ["x&echo injected"] ["%OS%"]"#
        );
    }
    assert_eq!(s.look("made"), made("sha256", "reftable", "main"));
    let out = s.simulate(&["--", "cmd", "/c", "exit 70000"]);
    assert_eq!(out.status.code(), Some(70000));
}

#[cfg(unix)]
#[test]
fn signals() {
    use std::io::Read as _;
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    let out = s.simulate(&["--", "sh", "-c", "kill -TERM $$"]);
    assert_eq!(out.status.code(), Some(143));

    // SIGTERM to the tool alone reaches the command, and the tool cleans up.
    let script = "trap 'exit 9' TERM; echo ready; while :; do sleep 0.05; done";
    let mut child = s
        .command(&["--", "sh", "-c", script])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0; 6];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut ready)
        .unwrap();
    let pid = child.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(child.wait().unwrap().code(), Some(9));
    s.assert_no_leftovers();
}

#[cfg(unix)]
#[test]
fn scripts_run_with_their_pins() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    s.write(
        "work/my tests.sh",
        "#!/bin/sh\nset -e\ngit init -q plain\ngit -c init.defaultObjectFormat=sha1 init -q pinned\nGIT_DEFAULT_REF_FORMAT=files git init -q env\n",
    );
    make_executable(&s.path("work/my tests.sh"));
    let out = s.simulate(&["--", "./my tests.sh"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(s.look("plain"), made("sha256", "reftable", "main"));
    assert_eq!(s.look("pinned"), made("sha1", "reftable", "main"));
    assert_eq!(s.look("env"), made("sha256", "files", "main"));
}

/// `git -c alias.x='!<script>' x`: a script on every system.
fn script(text: &str) -> [String; 4] {
    [
        "git".into(),
        "-c".into(),
        format!("alias.x=!{text}"),
        "x".into(),
    ]
}

fn compare(s: &Sandbox, options: &[&str], text: &str) -> Output {
    let cmd = script(text);
    let cmd: Vec<&str> = cmd.iter().map(String::as_str).collect();
    s.simulate(&[&["--compare"], options, &["--"], &cmd[..]].concat())
}

#[test]
fn compare_reports_the_four_outcomes() {
    if !modern() {
        return;
    }
    let needs = |hash: &str| {
        format!(
            "echo run >> log; rm -rf r; git init -q r; test $(git -C r rev-parse --show-object-format) = {hash}"
        )
    };
    let cases = [
        (
            vec![],
            "echo run >> log".to_string(),
            0,
            "passes today, passes with",
        ),
        (
            vec![],
            needs("sha1"),
            1,
            "PASSES TODAY, FAILS with the defaults of Git 3.0 for sha256, reftable, main, bare (status 1)",
        ),
        (
            vec![],
            "echo run >> log; exit 7".into(),
            2,
            "already fails without Git 3.0",
        ),
        (vec![], needs("sha256"), 3, "not caused by Git 3.0"),
        // The part that breaks it is left out, or the only one.
        (
            vec!["--without", "sha256"],
            needs("sha1"),
            0,
            "for reftable, main, bare",
        ),
        (
            vec!["--only", "sha256"],
            needs("sha1"),
            1,
            "for sha256 (status 1)",
        ),
    ];
    std::thread::scope(|scope| {
        for (options, text_, want, says) in &cases {
            scope.spawn(move || {
                let s = Sandbox::new();
                let out = compare(&s, options, text_);
                let err = text(&out.stderr);
                assert_eq!(out.status.code(), Some(*want), "{text_}: {err}");
                assert!(err.contains(says), "{says}: {err}");
                assert!(err.contains("runs the command twice"), "{err}");
                assert!(!err.contains("same defaults"), "{err}");
                assert_eq!(text(&out.stdout), "");
                let log = std::fs::read_to_string(s.path("work/log")).unwrap();
                assert_eq!(log.lines().count(), 2, "{err}");
            });
        }
    });
}

#[test]
fn compare_does_not_blame_git_when_nothing_differs() {
    if !modern() {
        return;
    }
    // Leftovers of the first run make the second one fail.
    let s = Sandbox::new();
    s.write("home/.gitconfig", PINS);
    let out = compare(&s, &[], "mkdir made");
    let err = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("warning: simulate: both runs have the same defaults"),
        "{err}"
    );
    assert!(err.contains("the cause is something else"), "{err}");
}

#[test]
fn compare_with_another_git() {
    if !modern() {
        return;
    }
    let s = Sandbox::new().shim("2.99.7", "NOTHING");
    let bin = s
        .path("shim")
        .join(if cfg!(windows) { "git.cmd" } else { "git" });
    let mut cmd = s.command(&[
        "--compare",
        "--git",
        bin.to_str().unwrap(),
        "--",
        "git",
        "version",
    ]);
    let out = cmd
        .env("PATH", std::env::var_os("PATH").unwrap())
        .output()
        .unwrap();
    let err = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let got = text(&out.stdout);
    let versions: Vec<&str> = got.lines().collect();
    assert_eq!(versions.len(), 2, "{got}");
    assert_ne!(versions[0], "git version 2.99.7");
    assert_eq!(versions[1], "git version 2.99.7");
    s.assert_no_leftovers();
}

#[test]
fn compare_input_and_errors() {
    if !modern() {
        return;
    }
    // Both runs get the same input: none.
    let s = Sandbox::new();
    let cmd = s.command(&["--compare", "--", "git", "stripspace"]);
    let mut cmd = assert_cmd::Command::from_std(cmd);
    cmd.write_stdin("a\n").assert().code(0).stdout("");
    let out = s.simulate(&["--compare", "--", "no-such-command-here"]);
    assert_eq!(out.status.code(), Some(127));
}

/// A temporary directory whose name is code in both shells.
fn hostile(s: Sandbox) -> (Sandbox, PathBuf) {
    let tmp = s.path("t'm $(exit 3) `x` \u{e9}\u{2019}");
    std::fs::create_dir(&tmp).unwrap();
    let mut s = s;
    for name in ["TMPDIR", "TEMP", "TMP"] {
        s = s.env(name, tmp.to_str().unwrap());
    }
    (s, tmp)
}

fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

/// `--print-env`: the text for the shell, and the last line of stderr, which
/// undoes it.
fn printed(s: &Sandbox, args: &[&str]) -> (String, String) {
    let out = s.simulate(&[&["--print-env"], args].concat());
    let err = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let undo = err.lines().last().unwrap().trim().to_string();
    (String::from_utf8(out.stdout).unwrap(), undo)
}

const PRINTED_CHECK: &str =
    "git init -q plain\ngit -c init.defaultObjectFormat=sha1 init -q pinned\n";

fn assert_printed(s: &Sandbox, tmp: &Path, out: &Output) {
    assert!(out.status.success(), "{}", text(&out.stderr));
    // The branch is a pin in the global config.
    assert_eq!(s.look("plain"), made("sha256", "reftable", "trunk"));
    assert_eq!(s.look("pinned"), made("sha1", "reftable", "trunk"));
    assert_eq!(s.look("undone"), made("sha1", "files", "trunk"));
    assert_eq!(count(tmp), 0);
}

#[test]
fn print_env_for_sh() {
    if !modern() {
        return;
    }
    let (s, tmp) = hostile(Sandbox::new());
    s.write("home/.gitconfig", "[init]\n\tdefaultBranch = trunk\n");
    let (env, undo) = printed(&s, &["sh"]);
    assert_eq!(count(&tmp), 1);
    s.write(
        "work/t.sh",
        &format!("set -e\n{env}{PRINTED_CHECK}{undo}\ngit init -q undone\n"),
    );
    let mut cmd = Command::new("git");
    s.isolate(&mut cmd);
    let out = cmd.args(["-c", "alias.x=!sh t.sh", "x"]).output().unwrap();
    assert_printed(&s, &tmp, &out);
}

#[test]
fn print_env_for_powershell() {
    if !modern() {
        return;
    }
    let (s, tmp) = hostile(Sandbox::new());
    s.write("home/.gitconfig", "[init]\n\tdefaultBranch = trunk\n");
    let mut ran = 0;
    for program in ["powershell", "pwsh"] {
        let mut cmd = Command::new(program);
        s.isolate(&mut cmd);
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
        ])
        .args(["-File", "t.ps1"]);
        let (env, undo) = printed(&s, &["pwsh"]);
        assert_eq!(count(&tmp), 1);
        s.write(
            "work/t.ps1",
            &format!(
                "$ErrorActionPreference = 'Stop'\n{env}{PRINTED_CHECK}{undo}\ngit init -q undone\n"
            ),
        );
        let Ok(out) = cmd.output() else {
            std::fs::remove_dir_all(&tmp).unwrap();
            std::fs::create_dir(&tmp).unwrap();
            continue;
        };
        assert_printed(&s, &tmp, &out);
        for repo in ["plain", "pinned", "undone"] {
            std::fs::remove_dir_all(s.path("work").join(repo)).unwrap();
        }
        ran += 1;
    }
    assert!(ran > 0 || cfg!(not(windows)), "no PowerShell");
}

#[test]
fn print_env_for_github() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    std::fs::create_dir(s.path("runner temp")).unwrap();
    let temp = s.path("runner temp");
    let s = s.env("RUNNER_TEMP", temp.to_str().unwrap());
    let (env, _) = printed(&s, &["github", "--only", "sha256,main"]);
    let lines: Vec<&str> = env.lines().collect();
    let [head, value, end] = lines[..] else {
        panic!("{env}")
    };
    assert_eq!(head, format!("GIT_CONFIG_SYSTEM<<{end}"));
    assert!(Path::new(value).starts_with(&temp), "{value}");
    let mut cmd = Command::new("git");
    s.isolate(&mut cmd);
    cmd.env("GIT_CONFIG_SYSTEM", value);
    assert!(cmd.args(["init", "-q", "repo"]).status().unwrap().success());
    assert_eq!(s.look("repo"), made("sha256", "files", "main"));

    // Not on top of itself: `--only` would not leave the others out.
    let s = s.env("GIT_CONFIG_SYSTEM", value);
    for args in [&["--print-env", "sh"][..], &["--compare", "--", "git"]] {
        let out = s.simulate(args);
        assert_eq!(out.status.code(), Some(125));
        assert_eq!(text(&out.stdout), "");
        assert!(text(&out.stderr).contains("already on"));
    }
}

#[test]
fn print_env_errors_print_nothing() {
    let s = Sandbox::new().env("RUNNER_TEMP", "");
    for (args, why) in [
        (&["github"][..], "RUNNER_TEMP is not set"),
        (&["sh", "--git", "x/git"], "first on PATH"),
        (&["fish"], "possible values"),
        (&["sh", "--", "git"], "cannot be used with"),
    ] {
        let out = s.simulate(&[&["--print-env"], args].concat());
        assert_eq!(out.status.code(), Some(125), "{args:?}");
        assert_eq!(text(&out.stdout), "");
        assert!(text(&out.stderr).contains(why), "{}", text(&out.stderr));
    }
}

/// Ctrl-C in a console of its own: everything stops, nothing is left.
#[cfg(windows)]
#[test]
fn ctrl_c_on_windows() {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PRESS: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -Namespace W -Name K -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool SetConsoleCtrlHandler(System.IntPtr h, bool add); [DllImport("kernel32.dll")] public static extern bool GenerateConsoleCtrlEvent(uint e, uint group);'
# A child inherits whether Ctrl-C is ignored.
[void][W.K]::SetConsoleCtrlHandler([IntPtr]::Zero, $false)
$i = New-Object System.Diagnostics.ProcessStartInfo $env:TOOL, $env:TOOL_ARGS
$i.UseShellExecute = $false
$p = [System.Diagnostics.Process]::Start($i)
[void][W.K]::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
$end = (Get-Date).AddSeconds(240)
while (-not (Test-Path log)) {
  if ($p.HasExited -or (Get-Date) -gt $end) { exit 90 }
  Start-Sleep -Milliseconds 50
}
# cmd loses a Ctrl-C between two commands, so press it again as a user does.
for ($n = 0; $n -lt 8; $n++) {
  Start-Sleep -Milliseconds 300
  if (-not [W.K]::GenerateConsoleCtrlEvent(0, 0)) { exit 91 }
  if ($p.WaitForExit(700)) { exit $p.ExitCode }
}
$p.Kill()
exit 92
"#;
    if !modern() {
        return;
    }
    std::thread::scope(|scope| {
        for options in ["", "--compare "] {
            scope.spawn(move || {
                let s = Sandbox::new();
                s.write("work/press.ps1", PRESS);
                let mut cmd = Command::new("powershell");
                s.isolate(&mut cmd);
                let out = cmd
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-ExecutionPolicy",
                        "Bypass",
                    ])
                    .args(["-File", "press.ps1"])
                    .env("TOOL", assert_cmd::cargo::cargo_bin!("git3-audit"))
                    .env(
                        "TOOL_ARGS",
                        format!(
                            "simulate {options}-- cmd /d /c \"echo run>> log& ping -n 15 127.0.0.1 >nul\""
                        ),
                    )
                    .stdin(std::process::Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .unwrap();
                let err = text(&out.stderr);
                let code = out.status.code().unwrap();
                assert!(![0, 1, 90, 91, 92].contains(&code), "{code}: {err}");
                if !options.is_empty() {
                    assert_eq!(code, 130, "{err}");
                    assert!(err.contains("stopped, so there is no result"), "{err}");
                    assert!(!err.contains("run 2 of 2"), "{err}");
                }
                let log = std::fs::read_to_string(s.path("work/log")).unwrap();
                assert_eq!(log.lines().count(), 1);
                s.assert_no_leftovers();
            });
        }
    });
}

/// SIGTERM to the tool ends the first run, and there is no second one.
#[cfg(unix)]
#[test]
fn compare_stops_after_a_signal() {
    if !modern() {
        return;
    }
    let s = Sandbox::new();
    let script =
        "echo run >> log; trap 'exit 0' TERM; kill -TERM $PPID; while :; do sleep 0.05; done";
    let out = s.simulate(&["--compare", "--", "sh", "-c", script]);
    assert_eq!(out.status.code(), Some(143), "{}", text(&out.stderr));
    let log = std::fs::read_to_string(s.path("work/log")).unwrap();
    assert_eq!(log.lines().count(), 1);
    // A command ended by Ctrl-C.
    let out = s.simulate(&["--compare", "--", "sh", "-c", "kill -INT $$"]);
    assert_eq!(out.status.code(), Some(130));
    assert!(!text(&out.stderr).contains("run 2 of 2"));
}
