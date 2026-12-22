//! File accesses: redirects, file tests and a table of common commands with
//! argument roles (arch §6.3).

use super::paths::PathExpr;
use super::{CommandCall, Redirect, Span, TestOp, Word};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccessMode {
    Read,
    Write,
    Append,
    Delete,
    Move,
    List,
    Exists,
    /// A git-dir path is built, its use is not visible (`p = join(…)`).
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessVia {
    Redirect,
    Cmd,
    Test,
    /// A file function in source code.
    Api,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAccess {
    /// Span of the path word.
    pub span: Span,
    pub path: PathExpr,
    pub mode: AccessMode,
    pub via: AccessVia,
    pub degraded: bool,
}

#[derive(Clone, Copy)]
enum Role {
    /// Every operand is read.
    Read,
    /// First operand is a pattern/program unless given by option.
    PatternThenRead {
        pattern_opts: &'static [&'static str],
    },
    /// First operand is read (`source f args…`).
    FirstRead,
    /// `sed`: with `-i`, operands after the script are written.
    Sed,
    Write,
    /// `tee`: write, or append with `-a`.
    Tee,
    /// Last operand written, others read.
    Copy,
    /// Last operand written, others moved.
    Move,
    Delete,
    List,
    /// `find`: operands before the first expression.
    Find,
    /// `test` / `[`.
    Test,
}

struct Spec {
    names: &'static [&'static str],
    role: Role,
    takes_value: &'static [&'static str],
}

const TABLE: &[Spec] = &[
    Spec {
        names: &[
            "cat",
            "wc",
            "less",
            "more",
            "diff",
            "cmp",
            "uniq",
            "xxd",
            "od",
            "md5sum",
            "sha1sum",
            "sha256sum",
        ],
        role: Role::Read,
        takes_value: &[],
    },
    Spec {
        names: &["head", "tail"],
        role: Role::Read,
        takes_value: &["-n", "-c", "--lines", "--bytes"],
    },
    Spec {
        names: &["cut"],
        role: Role::Read,
        takes_value: &["-d", "-f", "-c", "-b"],
    },
    Spec {
        names: &["sort"],
        role: Role::Read,
        takes_value: &["-k", "-t", "-o", "-S", "-T"],
    },
    Spec {
        names: &["grep", "egrep", "fgrep", "rg"],
        role: Role::PatternThenRead {
            pattern_opts: &["-e", "-f", "--regexp", "--file"],
        },
        takes_value: &[
            "-e",
            "-f",
            "-m",
            "-A",
            "-B",
            "-C",
            "-g",
            "-t",
            "-T",
            "--regexp",
            "--file",
            "--max-count",
            "--glob",
            "--type",
        ],
    },
    Spec {
        names: &["awk", "gawk", "mawk", "nawk"],
        role: Role::PatternThenRead {
            pattern_opts: &["-f"],
        },
        takes_value: &["-f", "-v", "-F"],
    },
    Spec {
        names: &["source", "."],
        role: Role::FirstRead,
        takes_value: &[],
    },
    Spec {
        names: &["sed", "gsed"],
        role: Role::Sed,
        takes_value: &["-e", "-f", "-l", "--expression", "--file"],
    },
    Spec {
        names: &["touch", "mkdir", "truncate"],
        role: Role::Write,
        takes_value: &[
            "-d",
            "-r",
            "-t",
            "-m",
            "-s",
            "--mode",
            "--size",
            "--reference",
        ],
    },
    Spec {
        names: &["tee"],
        role: Role::Tee,
        takes_value: &[],
    },
    Spec {
        names: &["cp", "install", "ln"],
        role: Role::Copy,
        takes_value: &[
            "-m", "-o", "-g", "-S", "--mode", "--owner", "--group", "--suffix",
        ],
    },
    Spec {
        names: &["mv"],
        role: Role::Move,
        takes_value: &["-S", "--suffix"],
    },
    Spec {
        names: &["rm", "unlink", "rmdir", "shred"],
        role: Role::Delete,
        takes_value: &[],
    },
    Spec {
        names: &["ls", "tree", "du"],
        role: Role::List,
        takes_value: &["-I", "-L", "--ignore", "--hide"],
    },
    Spec {
        names: &["find"],
        role: Role::Find,
        takes_value: &[],
    },
    Spec {
        names: &["test", "["],
        role: Role::Test,
        takes_value: &[],
    },
];

const WRAPPERS: &[&str] = &[
    "sudo", "command", "exec", "nohup", "time", "doas", "builtin",
];
const EXISTS_OPS: &[&str] = &[
    "-e", "-f", "-d", "-s", "-r", "-w", "-x", "-L", "-h", "-a", "-p", "-S", "-b", "-c", "-g", "-u",
    "-k", "-O", "-G", "-N",
];

fn access(w: &Word, mode: AccessMode, via: AccessVia, degraded: bool) -> FileAccess {
    FileAccess {
        span: w.span.clone(),
        path: PathExpr::from_word(w),
        mode,
        via,
        degraded,
    }
}

/// Operands (non-options) of argv[1..], honouring `--` and value-taking options.
fn operands<'a>(args: &'a [Word], takes_value: &[&str]) -> Vec<&'a Word> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut rest = false;
    while i < args.len() {
        let w = &args[i];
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

fn has_opt(args: &[Word], pred: impl Fn(&str) -> bool) -> bool {
    args.iter()
        .filter_map(|w| w.text.as_deref())
        .take_while(|t| *t != "--")
        .any(pred)
}

/// Name of the program a command runs (basename, past `sudo`, `command`,
/// `exec`, …) and its arguments. `None` when the name is dynamic.
pub fn program(c: &CommandCall) -> Option<(&str, &[Word])> {
    if c.declaration {
        return None;
    }
    let mut argv: &[Word] = &c.argv;
    while let Some(first) = argv.first().and_then(|w| w.text.as_deref())
        && WRAPPERS.contains(&first)
    {
        argv = &argv[1..];
        while argv
            .first()
            .and_then(|w| w.text.as_deref())
            .is_some_and(|t| t.starts_with('-'))
        {
            argv = &argv[1..];
        }
    }
    let name = argv.first()?.text.as_deref()?;
    Some((name.rsplit('/').next().unwrap_or(name), &argv[1..]))
}

pub(super) fn from_command(c: &CommandCall) -> Vec<FileAccess> {
    let Some((name, args)) = program(c) else {
        return Vec::new();
    };
    let Some(spec) = TABLE.iter().find(|s| s.names.contains(&name)) else {
        return Vec::new();
    };
    let d = c.degraded;
    let ops = operands(args, spec.takes_value);
    let all = |mode| -> Vec<FileAccess> {
        ops.iter()
            .map(|w| access(w, mode, AccessVia::Cmd, d))
            .collect()
    };
    use AccessMode::*;
    match spec.role {
        Role::Read => all(Read),
        Role::PatternThenRead { pattern_opts } => {
            let skip = usize::from(!has_opt(args, |t| {
                pattern_opts
                    .iter()
                    .any(|p| t == *p || (p.starts_with("--") && t.starts_with(&format!("{p}="))))
            }));
            ops.iter()
                .skip(skip)
                .map(|w| access(w, Read, AccessVia::Cmd, d))
                .collect()
        }
        Role::FirstRead => ops
            .first()
            .map(|w| vec![access(w, Read, AccessVia::Cmd, d)])
            .unwrap_or_default(),
        Role::Sed => {
            let in_place = has_opt(args, |t| t.starts_with("-i") || t.starts_with("--in-place"));
            let script_given = has_opt(args, |t| {
                matches!(t, "-e" | "-f" | "--expression" | "--file")
            });
            let mode = if in_place { Write } else { Read };
            ops.iter()
                .skip(usize::from(!script_given))
                .map(|w| access(w, mode, AccessVia::Cmd, d))
                .collect()
        }
        Role::Write => all(Write),
        Role::Tee => all(if has_opt(args, |t| t == "-a" || t == "--append") {
            Append
        } else {
            Write
        }),
        Role::Copy | Role::Move => {
            let src_mode = if matches!(spec.role, Role::Move) {
                Move
            } else {
                Read
            };
            let n = ops.len();
            if n < 2 {
                return Vec::new();
            }
            ops.iter()
                .enumerate()
                .map(|(i, w)| {
                    access(
                        w,
                        if i + 1 == n { Write } else { src_mode },
                        AccessVia::Cmd,
                        d,
                    )
                })
                .collect()
        }
        Role::Delete => all(Delete),
        Role::List => all(List),
        Role::Find => args
            .iter()
            .take_while(|w| {
                w.text
                    .as_deref()
                    .is_none_or(|t| !(t.starts_with('-') || t == "(" || t == "!"))
            })
            .map(|w| access(w, List, AccessVia::Cmd, d))
            .collect(),
        Role::Test => {
            let mut out = Vec::new();
            for (i, w) in args.iter().enumerate() {
                if w.text.as_deref().is_some_and(|t| EXISTS_OPS.contains(&t))
                    && let Some(t) = args.get(i + 1)
                    && !t.is("]")
                {
                    out.push(access(t, Exists, AccessVia::Test, d));
                }
            }
            out
        }
    }
}

pub(super) fn from_redirect(r: Redirect) -> Option<FileAccess> {
    let op = r.op.as_str();
    let t = r.target.display();
    if t == "/dev/null" || t == "-" || t.chars().all(|c| c.is_ascii_digit()) || op.starts_with("<<")
    {
        return None;
    }
    if op.ends_with('&') && op != "&>" {
        return None; // fd duplication
    }
    let mode = if op.contains(">>") {
        AccessMode::Append
    } else if op.contains('>') {
        AccessMode::Write
    } else {
        AccessMode::Read
    };
    Some(access(&r.target, mode, AccessVia::Redirect, r.degraded))
}

/// `None` for `[[ x =~ re ]]`, which reads no file.
pub(super) fn from_test(t: TestOp) -> Option<FileAccess> {
    if t.op == "=~" {
        return None;
    }
    let mode = if EXISTS_OPS.contains(&t.op.as_str()) {
        AccessMode::Exists
    } else {
        AccessMode::Read
    };
    Some(access(&t.target, mode, AccessVia::Test, t.degraded))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::lex;

    fn acc(t: &str) -> Vec<(AccessMode, String)> {
        let (cmds, red) = lex::commands(t, 0..t.len());
        let mut v: Vec<FileAccess> = cmds.iter().flat_map(from_command).collect();
        v.extend(red.into_iter().filter_map(from_redirect));
        v.iter().map(|a| (a.mode, a.path.raw.clone())).collect()
    }

    #[test]
    fn command_roles() {
        use AccessMode::*;
        assert_eq!(
            acc("cat -n .git/HEAD x"),
            [(Read, ".git/HEAD".into()), (Read, "x".into())]
        );
        assert_eq!(acc("grep -q ref .git/HEAD"), [(Read, ".git/HEAD".into())]);
        assert_eq!(acc("grep -e a -e b f"), [(Read, "f".into())]);
        assert_eq!(
            acc("sed -i 's/a/b/' .git/config"),
            [(Write, ".git/config".into())]
        );
        assert_eq!(acc("sed -n 1p f"), [(Read, "f".into())]);
        assert_eq!(acc("tee -a log"), [(Append, "log".into())]);
        assert_eq!(
            acc("cp a b .git/hooks/"),
            [
                (Read, "a".into()),
                (Read, "b".into()),
                (Write, ".git/hooks/".into())
            ]
        );
        assert_eq!(
            acc("mv old new"),
            [(Move, "old".into()), (Write, "new".into())]
        );
        assert_eq!(
            acc("sudo rm -rf .git/refs/heads/x"),
            [(Delete, ".git/refs/heads/x".into())]
        );
        assert_eq!(acc("find .git/refs -type f"), [(List, ".git/refs".into())]);
        assert_eq!(
            acc("test -f .git/MERGE_HEAD"),
            [(Exists, ".git/MERGE_HEAD".into())]
        );
        assert_eq!(
            acc("[ -d .git ] && ls .git/refs"),
            [(Exists, ".git".into()), (List, ".git/refs".into())]
        );
        assert_eq!(acc("source ./env.sh a b"), [(Read, "./env.sh".into())]);
        assert!(acc("echo .git/HEAD").is_empty());
    }

    #[test]
    fn redirect_modes() {
        use AccessMode::*;
        assert_eq!(
            acc("x <in >out 2>>err 2>&1 >/dev/null"),
            [
                (Read, "in".into()),
                (Write, "out".into()),
                (Append, "err".into())
            ]
        );
    }
}
