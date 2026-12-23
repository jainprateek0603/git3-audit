//! `--print-env` (arch §8.1): the environment as text for a shell or for
//! GitHub Actions. The text is evaluated there, so no value may end its quotes.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;

use tempfile::TempDir;

use super::env::EnvChange;
use super::{fail, say};
use crate::{Error, Exit};

/// Who reads the output of `--print-env`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Shell {
    /// sh, bash, zsh: `env=$(git3-audit simulate --print-env sh) && eval "$env"`
    Sh,
    /// PowerShell: `git3-audit simulate --print-env pwsh | Out-String | Invoke-Expression`
    Pwsh,
    /// GitHub Actions: `git3-audit simulate --print-env github >> "$GITHUB_ENV"`
    Github,
}

/// A new directory for the config file, which this process leaves behind.
pub fn directory(shell: Shell) -> Result<TempDir, Error> {
    let root = match shell {
        Shell::Sh | Shell::Pwsh => std::env::temp_dir(),
        Shell::Github => std::env::var_os("RUNNER_TEMP")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                fail("--print-env github: RUNNER_TEMP is not set; use it in a GitHub Actions job")
            })?,
    };
    std::path::absolute(&root)
        .and_then(|root| {
            tempfile::Builder::new()
                .prefix("git3-audit-env-")
                .tempdir_in(root)
        })
        .map_err(|e| {
            fail(format!(
                "cannot create a directory in {}: {e}",
                root.display()
            ))
        })
}

/// Print the variables on stdout and how to undo them on stderr.
pub fn run(shell: Shell, change: &EnvChange, dir: TempDir) -> Result<Exit, Error> {
    let vars: Vec<(&str, &OsStr)> = change.sets().collect();
    if vars.is_empty() {
        say(
            "simulate: ",
            "nothing to print: variables you have set replace every default",
        );
        return Ok(Exit::Clean);
    }
    let mut out = Vec::new();
    for (name, value) in &vars {
        out.extend(assign(shell, name, value)?);
    }
    // Only now, and at once: a reader must not get half of it.
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(&out)
        .and_then(|()| stdout.flush())
        .map_err(|e| fail(format!("cannot write to stdout: {e}")))?;

    let old: Vec<(&str, Option<OsString>)> = vars
        .iter()
        .map(|(name, _)| (*name, std::env::var_os(name)))
        .collect();
    let mut undo = undo(shell, &old)?;
    let keep = std::fs::read_dir(dir.path()).is_ok_and(|mut d| d.next().is_some());
    if keep {
        let path = dir.keep();
        match shell {
            Shell::Sh => {
                undo.push_str("rm -r ");
                undo.push_str(&String::from_utf8_lossy(&sh(path.as_os_str())?));
            }
            Shell::Pwsh => {
                let _ = write!(
                    undo,
                    "Remove-Item -Recurse -LiteralPath ({})",
                    pwsh(path.as_os_str())?
                );
            }
            // The runner empties RUNNER_TEMP after the job.
            Shell::Github => {}
        }
    }
    let undo = undo.trim_end_matches([' ', ';']);
    say(
        "simulate: ",
        &match shell {
            Shell::Sh | Shell::Pwsh => {
                format!("the variables apply until this shell ends. To undo them:\n  {undo}")
            }
            Shell::Github => format!(
                "with `>> \"$GITHUB_ENV\"` the variables apply to all later steps of this job, but not in container actions. To undo them in one step, start its bash script with:\n  {undo}"
            ),
        },
    );
    Ok(Exit::Clean)
}

fn assign(shell: Shell, name: &str, value: &OsStr) -> Result<Vec<u8>, Error> {
    Ok(match shell {
        // `;`, so that an `eval` without quotes, which joins the lines, works.
        Shell::Sh => {
            let value = sh(value)?;
            [b"export ", name.as_bytes(), b"=", &value, b";\n"].concat()
        }
        Shell::Pwsh => format!("$env:{name} = {}\n", pwsh(value)?).into_bytes(),
        Shell::Github => {
            let end = format!("git3_audit_{}", crate::report::github::token()?);
            format!("{name}<<{end}\n{}\n{end}\n", utf8(value)?).into_bytes()
        }
    })
}

/// Commands that restore the old values, on one line.
fn undo(shell: Shell, old: &[(&str, Option<OsString>)]) -> Result<String, Error> {
    let mut out = String::new();
    for (name, value) in old {
        let _ = match (shell, value) {
            (Shell::Pwsh, None) => write!(out, "Remove-Item Env:{name}; "),
            (Shell::Pwsh, Some(v)) => write!(out, "$env:{name} = {}; ", pwsh(v)?),
            (_, None) => write!(out, "unset {name}; "),
            (_, Some(v)) => write!(out, "export {name}={}; ", String::from_utf8_lossy(&sh(v)?)),
        };
    }
    Ok(out)
}

fn utf8(value: &OsStr) -> Result<&str, Error> {
    value.to_str().ok_or_else(|| {
        fail(format!(
            "--print-env: {} is not valid Unicode and cannot be printed",
            value.display()
        ))
    })
}

/// In single quotes, where a POSIX shell reads everything but `'` as it is.
fn sh(value: &OsStr) -> Result<Vec<u8>, Error> {
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(value);
    #[cfg(not(unix))]
    let bytes = utf8(value)?.as_bytes();
    let mut out = vec![b'\''];
    for b in bytes {
        match b {
            b'\'' => out.extend(b"'\\''"),
            b => out.push(*b),
        }
    }
    out.push(b'\'');
    Ok(out)
}

/// One line of ASCII: `'a'+[char]0xe9+'b'`. PowerShell decodes the output of
/// programs with the console code page, reads it line by line, and takes
/// typographic quotes for `'`, so all other characters are written as numbers.
fn pwsh(value: &OsStr) -> Result<String, Error> {
    #[cfg(windows)]
    let units = std::os::windows::ffi::OsStrExt::encode_wide(value);
    #[cfg(not(windows))]
    let units = utf8(value)?.encode_utf16();
    let mut out = String::from("'");
    for unit in units {
        match u8::try_from(unit) {
            Ok(b'\'') => out.push_str("''"),
            Ok(b @ b' '..=b'~') => out.push(char::from(b)),
            _ => {
                let _ = write!(out, "'+[char]0x{unit:x}+'");
            }
        }
    }
    out.push('\'');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTILE: &str =
        "a b'c\"d$(echo x)`echo y`$HOME\\ %OS% ;&|\u{2019}; 'z' \u{e9}\u{1f600}\nnext\r\n#end";

    #[test]
    fn github_uses_a_new_delimiter() {
        let print = || {
            let out = assign(Shell::Github, "X", OsStr::new(HOSTILE)).unwrap();
            String::from_utf8(out).unwrap()
        };
        let text = print();
        let end = text.lines().next().unwrap().strip_prefix("X<<").unwrap();
        assert_eq!(text, format!("X<<{end}\n{HOSTILE}\n{end}\n"));
        assert!(end.len() > 32 && !print().contains(end));
    }

    #[test]
    fn powershell_text_is_one_ascii_line() {
        assert_eq!(pwsh(OsStr::new("a'b")).unwrap(), "'a''b'");
        assert_eq!(
            pwsh(OsStr::new("\u{e9}\n")).unwrap(),
            "''+[char]0xe9+''+[char]0xa+''"
        );
        let text = pwsh(OsStr::new(HOSTILE)).unwrap();
        assert!(text.bytes().all(|b| (b' '..=b'~').contains(&b)), "{text}");
    }

    /// The real shells must give back the same text and run nothing.
    #[test]
    fn real_shells_read_the_value_back() {
        let run = |program: &str, args: &[&str], script: &str| {
            use std::process::{Command, Stdio};
            let mut child = Command::new(program)
                .args(args)
                // Not in a repository, whose state would matter to Git.
                .current_dir(std::env::temp_dir())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .ok()?;
            let sent = child.stdin.take().unwrap().write_all(script.as_bytes());
            let out = child.wait_with_output().unwrap();
            sent.unwrap();
            assert!(out.status.success(), "{program}: {script}");
            Some(String::from_utf8(out.stdout).unwrap())
        };
        let value = OsStr::new(HOSTILE);
        let mut text = String::from_utf8(assign(Shell::Sh, "X", value).unwrap()).unwrap();
        text.push_str("printf '%s' \"$X\"");
        // Git runs aliases with its own sh, which is not on PATH everywhere.
        let args = ["-c", "alias.x=!sh -s", "x"];
        let got = run("git", &args, &text).unwrap();
        // The sh of Git for Windows drops the CR of a script; no path has one.
        let want = if cfg!(windows) {
            HOSTILE.replace('\r', "")
        } else {
            HOSTILE.into()
        };
        assert_eq!(got, want);

        let mut text = String::from_utf8(assign(Shell::Pwsh, "X", value).unwrap()).unwrap();
        text.push_str("($env:X.ToCharArray() | ForEach-Object { [int]$_ }) -join ','\n");
        let want: Vec<String> = HOSTILE.encode_utf16().map(|u| u.to_string()).collect();
        let args = ["-NoProfile", "-NonInteractive", "-Command", "-"];
        let mut ran = 0;
        for program in ["powershell", "pwsh"] {
            if let Some(out) = run(program, &args, &text) {
                assert!(out.contains(&want.join(",")), "{program}: {out}");
                ran += 1;
            }
        }
        assert!(ran > 0 || cfg!(not(windows)), "no PowerShell");
    }
}
