//! Find programs. On Windows a command such as `npm` is a `.cmd` file, which
//! only `cmd.exe` finds; we look it up through `PATHEXT` ourselves and let the
//! standard library quote its arguments, so no shell reads the command line.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found(PathBuf),
    /// There is a file, but the system cannot start it.
    NotExecutable(PathBuf),
    NotFound,
}

/// Search `name` as the system does: a name with a separator is a path,
/// another one is searched in `path`. The current directory is not searched.
pub fn on_path(name: &OsStr, path: Option<&OsStr>) -> Lookup {
    if has_separator(name) {
        return candidates(Path::new(name));
    }
    let mut blocked = Lookup::NotFound;
    for dir in path.map(std::env::split_paths).into_iter().flatten() {
        if cfg!(windows) && dir.as_os_str().is_empty() {
            continue;
        }
        match candidates(&dir.join(name)) {
            Lookup::NotFound => {}
            Lookup::NotExecutable(p) => {
                if blocked == Lookup::NotFound {
                    blocked = Lookup::NotExecutable(p);
                }
            }
            found => return found,
        }
    }
    blocked
}

/// The program a path given by the user names.
pub fn file(path: &Path) -> Option<PathBuf> {
    match candidates(path) {
        Lookup::Found(p) => Some(p),
        _ => None,
    }
}

fn has_separator(name: &OsStr) -> bool {
    name.as_encoded_bytes()
        .iter()
        .any(|b| *b == b'/' || (cfg!(windows) && matches!(b, b'\\' | b':')))
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

#[cfg(not(windows))]
fn candidates(path: &Path) -> Lookup {
    #[cfg(unix)]
    let executable = |m: &std::fs::Metadata| {
        use std::os::unix::fs::PermissionsExt as _;
        m.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = |_: &std::fs::Metadata| true;
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && executable(&m) => Lookup::Found(absolute(path)),
        Ok(_) => Lookup::NotExecutable(absolute(path)),
        Err(_) => Lookup::NotFound,
    }
}

#[cfg(windows)]
fn candidates(path: &Path) -> Lookup {
    let list = std::env::var("PATHEXT").unwrap_or_default();
    with_extensions(path, &list)
}

/// `path` itself when it ends in one of the extensions in `list`, else `path`
/// plus the first extension that exists. The extensionless `npm` next to
/// `npm.cmd` is a script for Unix shells.
#[cfg(windows)]
fn with_extensions(path: &Path, list: &str) -> Lookup {
    // A Store app such as `python.exe` is a link that cannot be followed.
    let is_file = |p: &Path| {
        std::fs::metadata(p)
            .or_else(|_| std::fs::symlink_metadata(p))
            .is_ok_and(|m| !m.is_dir())
    };
    let mut exts: Vec<&str> = list.split(';').filter(|e| e.len() > 1).collect();
    if exts.is_empty() {
        exts = vec![".COM", ".EXE", ".BAT", ".CMD"];
    }
    let known = path.extension().is_some_and(|x| {
        exts.iter()
            .any(|e| x.eq_ignore_ascii_case(e.trim_start_matches('.')))
    });
    if known && is_file(path) {
        return Lookup::Found(absolute(path));
    }
    for ext in &exts {
        let mut name = path.as_os_str().to_owned();
        name.push(ext.to_ascii_lowercase());
        if is_file(Path::new(&name)) {
            return Lookup::Found(absolute(Path::new(&name)));
        }
    }
    if is_file(path) {
        Lookup::NotExecutable(absolute(path))
    } else {
        Lookup::NotFound
    }
}

/// Whether this is the `bash` or `wsl` of Windows, which starts a Linux system.
pub fn is_wsl(program: &Path) -> bool {
    let stem = program.file_stem().unwrap_or_default();
    let dir = program
        .parent()
        .and_then(Path::file_name)
        .unwrap_or_default();
    (stem.eq_ignore_ascii_case("bash") || stem.eq_ignore_ascii_case("wsl"))
        && ["system32", "sysnative", "windowsapps"]
            .iter()
            .any(|d| dir.eq_ignore_ascii_case(d))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn pathext_order_and_scripts_without_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a a"), tmp.path().join("b"));
        for d in [&a, &b] {
            std::fs::create_dir(d).unwrap();
        }
        for f in ["npm", "npm.cmd", "npm.ps1", "x.y.exe", "only", "t.sh"] {
            std::fs::write(a.join(f), "").unwrap();
        }
        std::fs::write(b.join("only.bat"), "").unwrap();
        std::fs::write(b.join("npm.exe"), "").unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        let find = |n: &str| on_path(OsStr::new(n), Some(&path));
        assert_eq!(find("npm"), Lookup::Found(a.join("npm.cmd")));
        assert_eq!(find("NPM.CMD"), Lookup::Found(a.join("NPM.CMD")));
        assert_eq!(find("npm.exe"), Lookup::Found(b.join("npm.exe")));
        assert_eq!(find("x.y"), Lookup::Found(a.join("x.y.exe")));
        assert_eq!(find("only"), Lookup::Found(b.join("only.bat")));
        assert_eq!(find("t.sh"), Lookup::NotExecutable(a.join("t.sh")));
        assert_eq!(find("nope"), Lookup::NotFound);
        let full = format!("{}/npm", a.to_str().unwrap().replace('\\', "/"));
        assert_eq!(find(&full), Lookup::Found(a.join("npm.cmd")));
        assert_eq!(
            with_extensions(&a.join("npm"), ".PS1;.CMD"),
            Lookup::Found(a.join("npm.ps1"))
        );
        assert_eq!(
            with_extensions(&a.join("npm"), ""),
            Lookup::Found(a.join("npm.cmd"))
        );
    }

    #[test]
    fn wsl_programs() {
        assert!(is_wsl(Path::new(r"C:\Windows\System32\bash.exe")));
        assert!(is_wsl(Path::new(r"C:\Windows\system32\wsl.exe")));
        assert!(!is_wsl(Path::new(r"C:\Program Files\Git\bin\bash.exe")));
        assert!(!is_wsl(Path::new(r"C:\Windows\System32\cmd.exe")));
    }
}
