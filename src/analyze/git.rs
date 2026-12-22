//! `GitCall`: one invocation of git, however spelled (arch §6.3).
//!
//! Prefix commands are unwrapped (`sudo`, `env A=b`, `timeout 5m`, …), the
//! executable is recognised (`git`, `git.exe`, `*/git`, `$GIT`, dashed
//! `git-<sub>`), and global options are parsed with git(1)'s arity.

use super::{CommandCall, Span, Word};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// `git <sub>` in a shell.
    Shell,
    /// `git-<sub>` (dashed form).
    Dashed,
    /// `["git", "<sub>"]` in source code.
    ListForm,
    /// A command string run by source code (`os.system("git …")`).
    StringCmd,
}

/// `-c key=value`. Key normalised: section and name lower-case, subsection kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPair {
    /// `None` when the key itself is dynamic.
    pub key: Option<String>,
    /// `None` when dynamic. `-c key` (no `=`) means `true`.
    pub value: Option<String>,
    pub word: Word,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitGlobals {
    pub config: Vec<ConfigPair>,
    /// `--config-env=key=ENVVAR`.
    pub config_env: Vec<Word>,
    /// `-C <dir>` in order (each is relative to the previous), plus `env -C`.
    pub dirs: Vec<Word>,
    pub git_dir: Option<Word>,
    pub work_tree: Option<Word>,
    pub namespace: Option<Word>,
    pub bare: bool,
    /// Other recognised globals (`--no-pager`, `-P`, …).
    pub other: Vec<String>,
    /// An unknown leading option ended global parsing (confidence −1).
    pub unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCall {
    /// From the executable to the last argument.
    pub span: Span,
    pub exe: Word,
    pub via: Via,
    /// `A=b git …` and `env A=b git …`.
    pub env: Vec<(String, Word)>,
    pub globals: GitGlobals,
    /// Subcommand (`init`, `whatchanged`); for dashed calls, the exe's suffix.
    pub sub: Option<Word>,
    pub args: Vec<Word>,
    /// `$GIT`, `${GIT:-git}` (confidence −1, separate from `degraded`).
    pub dynamic_exe: bool,
    pub degraded: bool,
    pub nested: bool,
    pub scopes: Vec<u32>,
    /// Index of the `CommandCall` in the region's facts.
    pub command: usize,
}

impl GitCall {
    pub fn sub_text(&self) -> Option<&str> {
        self.sub.as_ref().and_then(|w| w.text.as_deref())
    }

    /// Value of an env prefix: `None` = not set, `Some(None)` = dynamic.
    pub fn env_value(&self, name: &str) -> Option<Option<&str>> {
        self.env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, w)| w.text.as_deref())
    }

    /// Last `-c` value for a key (normalised with [`norm_key`]).
    pub fn config(&self, key: &str) -> Option<Option<&str>> {
        let key = norm_key(key);
        self.globals
            .config
            .iter()
            .rev()
            .find(|c| c.key.as_deref() == Some(key.as_str()))
            .map(|c| c.value.as_deref())
    }

    /// Value of `--opt=v` or `--opt v` (or `-o v`) among the arguments.
    /// `Some(None)`: present but dynamic or missing its value.
    pub fn opt_value(&self, names: &[&str]) -> Option<Option<&str>> {
        let mut found = None;
        for (i, a) in self.args.iter().enumerate() {
            let Some(t) = a.text.as_deref() else {
                continue;
            };
            if t == "--" {
                break;
            }
            for n in names {
                if t == *n {
                    found = Some(self.args.get(i + 1).and_then(|w| w.text.as_deref()));
                } else if let Some(v) = t.strip_prefix(n).and_then(|r| r.strip_prefix('='))
                    && n.starts_with("--")
                {
                    found = Some(Some(v));
                }
            }
        }
        found
    }

    /// Flag present among the arguments (before `--`).
    pub fn has_flag(&self, names: &[&str]) -> bool {
        self.args
            .iter()
            .filter_map(|w| w.text.as_deref())
            .take_while(|t| *t != "--")
            .any(|t| names.contains(&t))
    }

    /// Non-option arguments (after `--`, everything counts). Options listed in
    /// `takes_value` consume the next word.
    pub fn positionals(&self, takes_value: &[&str]) -> Vec<&Word> {
        let mut out = Vec::new();
        let mut i = 0;
        let mut rest = false;
        while i < self.args.len() {
            let w = &self.args[i];
            match w.text.as_deref() {
                Some("--") if !rest => rest = true,
                Some(t) if !rest && t.starts_with('-') && t.len() > 1 => {
                    if takes_value.contains(&t) {
                        i += 1;
                    }
                }
                _ => out.push(w),
            }
            i += 1;
        }
        out
    }
}

/// git config key normalisation: `Init.DefaultBranch` → `init.defaultbranch`,
/// `Remote.Origin.URL` → `remote.Origin.url`.
pub fn norm_key(k: &str) -> String {
    let parts: Vec<&str> = k.split('.').collect();
    if parts.len() >= 3 {
        let mid = parts[1..parts.len() - 1].join(".");
        format!(
            "{}.{}.{}",
            parts[0].to_ascii_lowercase(),
            mid,
            parts[parts.len() - 1].to_ascii_lowercase()
        )
    } else {
        k.to_ascii_lowercase()
    }
}

fn is_git_exe(s: &str) -> bool {
    let base = s.rsplit(['/', '\\']).next().unwrap_or(s);
    base == "git" || base.eq_ignore_ascii_case("git.exe")
}

/// Skip option words; `takes_arg` options consume the next word.
fn skip_opts(argv: &[Word], mut i: usize, takes_arg: &[&str]) -> usize {
    while let Some(Some(a)) = argv.get(i).map(|w| w.text.as_deref()) {
        if a == "--" {
            return i + 1;
        }
        if !a.starts_with('-') || a == "-" {
            break;
        }
        i += if takes_arg.contains(&a) { 2 } else { 1 };
    }
    i
}

fn config_pair(w: &Word) -> ConfigPair {
    let shown = w.display();
    let (k, v) = match shown.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (shown, None),
    };
    let key = (!k.contains('$') && !k.contains('`') && !k.is_empty()).then(|| norm_key(k));
    let value = match (&w.text, v) {
        (Some(_), Some(v)) => Some(v.to_string()),
        (Some(_), None) => Some("true".to_string()),
        (None, _) => None,
    };
    ConfigPair {
        key,
        value,
        word: w.clone(),
    }
}

pub(super) fn git_call(cmd: &CommandCall, index: usize) -> Option<GitCall> {
    let argv = &cmd.argv;
    if cmd.declaration {
        return None;
    }
    let mut env = cmd.env.clone();
    let mut pre_dirs: Vec<Word> = Vec::new();
    let mut i = 0;
    loop {
        let w = argv.get(i)?;
        match w.text.as_deref() {
            Some("command") => {
                if matches!(
                    argv.get(i + 1).and_then(|w| w.text.as_deref()),
                    Some("-v" | "-V")
                ) {
                    return None; // lookup, not a call
                }
                i = skip_opts(argv, i + 1, &[]);
            }
            Some("builtin" | "exec" | "nohup" | "doas" | "time") => {
                i = skip_opts(argv, i + 1, &["-a"])
            }
            Some("sudo") => {
                i = skip_opts(
                    argv,
                    i + 1,
                    &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U"],
                )
            }
            Some("nice") => i = skip_opts(argv, i + 1, &["-n"]),
            Some("stdbuf") => i = skip_opts(argv, i + 1, &["-i", "-o", "-e"]),
            Some("timeout") => {
                i = skip_opts(argv, i + 1, &["-s", "-k", "--signal", "--kill-after"]) + 1
            }
            Some("xargs") => {
                i = skip_opts(
                    argv,
                    i + 1,
                    &["-n", "-I", "-P", "-L", "-d", "-E", "-s", "-a"],
                )
            }
            Some("env") => {
                i += 1;
                while let Some(a) = argv.get(i) {
                    match a.text.as_deref() {
                        Some("-C" | "--chdir") => {
                            pre_dirs.extend(argv.get(i + 1).cloned());
                            i += 2;
                        }
                        Some("-u" | "-S" | "--unset") => i += 2,
                        Some(t) if t.starts_with('-') => i += 1,
                        _ => match a.display().split_once('=') {
                            Some((k, v)) if !k.is_empty() && !k.contains('$') => {
                                let kl = k.len() + 1;
                                env.push((
                                    k.to_string(),
                                    Word {
                                        text: a.text.as_ref().map(|_| v.to_string()),
                                        raw: v.to_string(),
                                        span: (a.span.start + kl).min(a.span.end)..a.span.end,
                                    },
                                ));
                                i += 1;
                            }
                            _ => break,
                        },
                    }
                }
            }
            _ => break,
        }
    }
    let exe = argv.get(i)?;
    let (dynamic_exe, dashed) = match exe.text.as_deref() {
        Some(t) if is_git_exe(t) => (false, None),
        Some(t) if t.starts_with("git-") && t.len() > 4 && !t.contains(['/', '\\']) => {
            let sub = t[4..].trim_end_matches(".exe").to_string();
            (
                false,
                Some(Word {
                    text: Some(sub),
                    raw: exe.raw.clone(),
                    span: exe.span.clone(),
                }),
            )
        }
        Some(_) => return None,
        None => {
            let r = exe.raw.trim_matches('"');
            if r.starts_with("$GIT") || r.starts_with("${GIT") {
                (true, None)
            } else {
                return None;
            }
        }
    };
    let mut g = GitGlobals {
        dirs: pre_dirs,
        ..GitGlobals::default()
    };
    let mut j = i + 1;
    if dashed.is_none() {
        while let Some(w) = argv.get(j) {
            // `--git-dir="$d/.git"`: a known option with a dynamic value
            let shown;
            let a = match w.text.as_deref() {
                Some(a) => a,
                None => {
                    shown = w.raw.replace(['"', '\''], "");
                    let known = ["--git-dir=", "--work-tree=", "--namespace="];
                    if !known.iter().any(|k| shown.starts_with(k)) {
                        break;
                    }
                    shown.as_str()
                }
            };
            let next = argv.get(j + 1);
            let value_of = |prefix: &str| -> Option<Word> {
                a.strip_prefix(prefix).map(|v| Word {
                    text: w.text.is_some().then(|| v.to_string()),
                    raw: v.to_string(),
                    span: (w.span.start + prefix.len()).min(w.span.end)..w.span.end,
                })
            };
            match a {
                "-C" => {
                    g.dirs.extend(next.cloned());
                    j += 2;
                }
                "-c" => {
                    if let Some(n) = next {
                        g.config.push(config_pair(n));
                    }
                    j += 2;
                }
                "--config-env" => {
                    g.config_env.extend(next.cloned());
                    j += 2;
                }
                "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" => {
                    let v = next.cloned();
                    match a {
                        "--git-dir" => g.git_dir = v,
                        "--work-tree" => g.work_tree = v,
                        "--namespace" => g.namespace = v,
                        _ => {}
                    }
                    j += 2;
                }
                "--bare" => {
                    g.bare = true;
                    j += 1;
                }
                "--version" | "-v" | "--help" | "-h" | "--html-path" | "--man-path"
                | "--info-path" => {
                    g.other.push(a.to_string());
                    j += 1;
                    break; // terminal: no subcommand
                }
                "-p"
                | "-P"
                | "--paginate"
                | "--no-pager"
                | "--no-replace-objects"
                | "--no-lazy-fetch"
                | "--no-optional-locks"
                | "--no-advice"
                | "--literal-pathspecs"
                | "--glob-pathspecs"
                | "--noglob-pathspecs"
                | "--icase-pathspecs"
                | "--exec-path" => {
                    g.other.push(a.to_string());
                    j += 1;
                }
                _ if a.starts_with("--git-dir=") => {
                    g.git_dir = value_of("--git-dir=");
                    j += 1;
                }
                _ if a.starts_with("--work-tree=") => {
                    g.work_tree = value_of("--work-tree=");
                    j += 1;
                }
                _ if a.starts_with("--namespace=") => {
                    g.namespace = value_of("--namespace=");
                    j += 1;
                }
                _ if a.starts_with("--config-env=") => {
                    g.config_env.extend(value_of("--config-env="));
                    j += 1;
                }
                _ if a.starts_with("--exec-path=")
                    || a.starts_with("--attr-source=")
                    || a.starts_with("--list-cmds=")
                    || a.starts_with("--super-prefix=") =>
                {
                    g.other.push(a.to_string());
                    j += 1;
                }
                _ if a.starts_with('-') && a.len() > 1 => {
                    g.unknown = true;
                    j += 1;
                    break;
                }
                _ => break,
            }
        }
    }
    let terminal = g.other.iter().any(|o| {
        matches!(
            o.as_str(),
            "--version" | "-v" | "--help" | "-h" | "--html-path" | "--man-path" | "--info-path"
        )
    });
    let via = if dashed.is_some() {
        Via::Dashed
    } else {
        Via::Shell
    };
    let (sub, args_from) = match dashed {
        Some(d) => (Some(d), i + 1),
        None if terminal => (None, j),
        None => (argv.get(j).cloned(), j + 1),
    };
    let args: Vec<Word> = argv.iter().skip(args_from).cloned().collect();
    let end = argv.last().map_or(exe.span.end, |w| w.span.end);
    Some(GitCall {
        span: exe.span.start..end,
        exe: exe.clone(),
        via,
        env,
        globals: g,
        sub,
        args,
        dynamic_exe,
        degraded: cmd.degraded,
        nested: cmd.nested,
        scopes: cmd.scopes.clone(),
        command: index,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::lex;

    fn call(t: &str) -> Option<GitCall> {
        let (cmds, _) = lex::commands(t, 0..t.len());
        let mut c = cmds.into_iter().next()?;
        c.degraded = false;
        git_call(&c, 0)
    }

    #[test]
    fn spellings_and_prefixes() {
        for t in [
            "git init",
            "/usr/bin/git init",
            "git.exe init",
            "sudo -u build git init",
            "env -i GIT_DEFAULT_HASH=sha1 git init",
            "timeout 5m nice -n 5 git init",
            "command git init",
            "exec git init",
        ] {
            assert_eq!(
                call(t)
                    .and_then(|g| g.sub_text().map(String::from))
                    .as_deref(),
                Some("init"),
                "{t}"
            );
        }
        assert!(call("command -v git").is_none());
        assert!(call("gitk --all").is_none());
        assert!(call("echo git init").is_none());
        let g = call("env -i GIT_DEFAULT_HASH=sha1 git init").unwrap();
        assert_eq!(g.env_value("GIT_DEFAULT_HASH"), Some(Some("sha1")));
        // git3-audit: ignore[G3401] test input
        let d = call("git-whatchanged --stat").unwrap();
        assert_eq!((d.via, d.sub_text()), (Via::Dashed, Some("whatchanged")));
        assert_eq!(d.args.len(), 1);
        let v = call("\"$GIT\" fetch").unwrap();
        assert!(
            v.dynamic_exe && !v.degraded,
            "dynamic exe is its own confidence step"
        );
    }

    #[test]
    fn globals_with_arity() {
        let g = call("git -C a -C b -c Init.DefaultBranch=main -c core.x --git-dir=.git --no-pager -P --work-tree w log -1").unwrap();
        assert_eq!(g.sub_text(), Some("log"));
        let dirs: Vec<_> = g.globals.dirs.iter().map(Word::display).collect();
        assert_eq!(dirs, ["a", "b"]);
        assert_eq!(g.config("init.defaultBranch"), Some(Some("main")));
        assert_eq!(g.config("core.x"), Some(Some("true")));
        assert_eq!(g.globals.git_dir.as_ref().map(Word::display), Some(".git"));
        assert_eq!(g.globals.work_tree.as_ref().map(Word::display), Some("w"));
        assert_eq!(g.globals.other, ["--no-pager", "-P"]);
        assert_eq!(g.args.len(), 1);
        assert!(!g.globals.unknown);
    }

    #[test]
    fn unknown_global_and_terminal_options() {
        let g = call("git --frobnicate init").unwrap();
        assert!(g.globals.unknown);
        assert_eq!(g.sub_text(), Some("init"));
        let v = call("git --version").unwrap();
        assert_eq!(v.sub, None);
        let c = call("git -c \"init.defaultBranch=$B\" init").unwrap();
        assert_eq!(c.config("init.defaultbranch"), Some(None), "dynamic value");
    }

    #[test]
    fn options_and_positionals() {
        let g = call("git init --object-format=sha1 -b main --bare repo").unwrap();
        assert_eq!(g.opt_value(&["--object-format"]), Some(Some("sha1")));
        assert_eq!(g.opt_value(&["-b", "--initial-branch"]), Some(Some("main")));
        assert!(g.has_flag(&["--bare"]));
        let p: Vec<_> = g
            .positionals(&["-b", "--initial-branch", "--template"])
            .iter()
            .map(|w| w.display())
            .collect();
        assert_eq!(p, ["repo"]);
        assert_eq!(norm_key("Remote.Origin.URL"), "remote.Origin.url");
    }
}
