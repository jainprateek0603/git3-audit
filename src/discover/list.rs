//! `--files-from`: an explicit list of files, e.g. what a pull request changed.
//!
//! The list only narrows the normal walk, so every safety check and ignore
//! file still applies and no listed path is opened by its own name. Paths are
//! relative to the scan root, or absolute. They cannot leave the scan root.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::Error;

/// The files to scan, as keys (see [`fold`]).
#[derive(Debug, Clone, Default)]
pub struct FileList {
    pub(super) files: BTreeSet<String>,
    /// Folders on the way to a listed file.
    dirs: BTreeSet<String>,
    /// Listed paths that are not below the scan root, as written.
    pub outside: Vec<String>,
}

impl FileList {
    /// Read the list from a file, or from stdin when `from` is `-`.
    pub fn read(from: &Path, root: &Path) -> Result<FileList, Error> {
        let stdin = from == Path::new("-");
        let bytes = if stdin {
            let mut buf = Vec::new();
            std::io::stdin().read_to_end(&mut buf).map(|_| buf)
        } else {
            std::fs::read(from)
        };
        let bytes = bytes.map_err(|source| Error::Io {
            path: if stdin { Path::new("<stdin>") } else { from }.to_path_buf(),
            source,
        })?;
        FileList::parse(&bytes, root)
    }

    pub fn parse(bytes: &[u8], root: &Path) -> Result<FileList, Error> {
        let io = |source| Error::Io {
            path: root.to_path_buf(),
            source,
        };
        let roots = [
            parts(&std::path::absolute(root).map_err(io)?),
            // An absolute path in the list may name the root's real location.
            parts(&root.canonicalize().map_err(io)?),
        ];
        let mut out = FileList::default();
        for name in split(bytes) {
            let path = to_path(name);
            let Some(key) = key(&path, &roots) else {
                out.outside.push(path.to_string_lossy().into_owned());
                continue;
            };
            for (i, _) in key.match_indices('/') {
                out.dirs.insert(key[..i].to_string());
            }
            out.files.insert(key);
        }
        Ok(out)
    }

    /// Is this file (scan-root relative, `/`) in the list?
    pub fn contains(&self, rel: &str) -> bool {
        self.key_of(rel).is_some()
    }

    /// Files in the list, those outside the scan root not counted.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The key of this file, if it is in the list.
    pub(super) fn key_of(&self, rel: &str) -> Option<String> {
        Some(fold(rel)).filter(|k| self.files.contains(k))
    }

    /// Does this folder hold a listed file?
    pub(super) fn has_dir(&self, rel: &str) -> bool {
        self.dirs.contains(&fold(rel))
    }
}

/// File names on Windows ignore case; the report shows the real name.
fn fold(rel: &str) -> String {
    if cfg!(windows) {
        rel.to_lowercase()
    } else {
        rel.to_string()
    }
}

/// Path below the scan root as a key; `None` outside. `..` is resolved in the
/// text only: the walk does not follow links either.
fn key(path: &Path, roots: &[Vec<String>; 2]) -> Option<String> {
    let below = |full: &[String], root: &[String]| {
        full.strip_prefix(root)
            .filter(|rel| !rel.is_empty())
            .map(|rel| rel.join("/"))
    };
    if path.is_absolute() {
        let full = parts(path);
        return roots.iter().find_map(|r| below(&full, r));
    }
    // `C:x` and `\x` on Windows depend on more than the scan root.
    if matches!(
        path.components().next()?,
        Component::Prefix(_) | Component::RootDir
    ) {
        return None;
    }
    let mut full = roots[0].clone();
    push(&mut full, path);
    below(&full, &roots[0])
}

fn parts(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    push(&mut out, path);
    out
}

fn push(out: &mut Vec<String>, path: &Path) {
    for c in path.components() {
        match c {
            // `\\?\C:\x` and `C:\x` are the same file.
            Component::Prefix(p) => out.push(match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    format!("{}:", char::from(d).to_ascii_lowercase())
                }
                Prefix::UNC(s, h) | Prefix::VerbatimUNC(s, h) => fold(&format!(
                    "//{}/{}",
                    s.to_string_lossy(),
                    h.to_string_lossy()
                )),
                _ => format!("?{}", p.as_os_str().to_string_lossy()),
            }),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(n) => out.push(fold(&n.to_string_lossy())),
        }
    }
}

/// Names in the list. A NUL anywhere means NUL-separated (`git diff -z`,
/// `find -print0`), else one per line, where Git writes unusual names in
/// quotes. Windows PowerShell 5 redirects as UTF-16.
fn split(bytes: &[u8]) -> Vec<Vec<u8>> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks().0.iter().map(|c| unit(*c)).collect();
        String::from_utf16_lossy(&units).into_bytes()
    };
    let text = if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        utf16(rest, u16::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        utf16(rest, u16::from_be_bytes)
    } else {
        let rest = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        rest.to_vec()
    };
    let nul = text.contains(&0);
    text.split(|b| *b == if nul { 0 } else { b'\n' })
        .map(|name| {
            if nul {
                return name.to_vec();
            }
            let name = name.strip_suffix(b"\r").unwrap_or(name);
            unquote(name).unwrap_or_else(|| name.to_vec())
        })
        .filter(|name| !name.is_empty())
        .collect()
}

/// Git's C-style quoting: `"caf\303\251.sh"`. `None`: not quoted that way.
fn unquote(name: &[u8]) -> Option<Vec<u8>> {
    let inner = name.strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    let mut it = inner.iter().copied();
    let mut out = Vec::new();
    while let Some(b) = it.next() {
        out.push(match b {
            b'"' => return None,
            b'\\' => match it.next()? {
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                c @ (b'"' | b'\\') => c,
                c @ b'0'..=b'3' => {
                    let mut n = c - b'0';
                    for _ in 0..2 {
                        let d = it.next().filter(|d| (b'0'..=b'7').contains(d))?;
                        n = n * 8 + (d - b'0');
                    }
                    n
                }
                _ => return None,
            },
            b => b,
        });
    }
    Some(out)
}

fn to_path(name: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    let name: OsString = std::os::unix::ffi::OsStringExt::from_vec(name);
    #[cfg(not(unix))]
    let name: OsString = String::from_utf8_lossy(&name).into_owned().into();
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(bytes: &[u8]) -> Vec<String> {
        split(bytes)
            .into_iter()
            .map(|n| String::from_utf8(n).unwrap())
            .collect()
    }

    #[test]
    fn separators_and_encodings() {
        assert_eq!(names(b"a.sh\nb c.sh\r\n\n"), ["a.sh", "b c.sh"]);
        assert_eq!(names(b"a\nb.sh\0\"c\".sh\0"), ["a\nb.sh", "\"c\".sh"]);
        assert_eq!(names(b"\xef\xbb\xbfa.sh"), ["a.sh"]);
        let le: Vec<u8> = "\u{feff}é.sh\r\nb.sh\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(names(&le), ["é.sh", "b.sh"]);
        assert!(names(b"").is_empty());
    }

    #[test]
    fn git_quotes_are_read() {
        assert_eq!(names(b"\"caf\\303\\251.sh\""), ["café.sh"]);
        assert_eq!(names(b"\"a\\tb\\\"c\\\\d\""), ["a\tb\"c\\d"]);
        for literal in [&b"\"a"[..], b"\"a\\q\"", b"\"a\"b\"", b"\"", b"\"\\777\""] {
            assert_eq!(split(literal), [literal.to_vec()]);
        }
    }

    #[test]
    fn paths_stay_below_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let abs = |p: &str| root.join(p).to_string_lossy().into_owned();
        let real = root.canonicalize().unwrap().join("real.sh");
        let inside = [
            "a.sh".to_string(),
            "./ci//b.sh".into(),
            "ci/../c.sh".into(),
            "../repo/d.sh".into(),
            abs("e.sh"),
            real.to_string_lossy().into_owned(),
        ];
        let outside = [
            "../x.sh".to_string(),
            "ci/../../repo2/x.sh".into(),
            "/etc/passwd".into(),
            dir.path().join("x.sh").to_string_lossy().into_owned(),
            ".".into(),
            abs(""),
        ];
        let text = [&inside[..], &outside[..]].concat().join("\n");
        let list = FileList::parse(text.as_bytes(), &root).unwrap();
        assert_eq!(
            list.files.iter().map(String::as_str).collect::<Vec<_>>(),
            ["a.sh", "c.sh", "ci/b.sh", "d.sh", "e.sh", "real.sh"]
        );
        assert_eq!(list.outside, outside);
        assert!(list.has_dir("ci") && !list.has_dir("c"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let upper = root.join("X.sh").to_string_lossy().to_uppercase();
        let text =
            format!("CI\\Sub/A.sh\n{upper}\nC:rel.sh\n\\abs.sh\n\\\\.\\COM1\n\\\\h\\s\\a.sh");
        let list = FileList::parse(text.as_bytes(), root).unwrap();
        assert!(list.contains("ci/sub/a.sh") && list.contains("x.sh"));
        assert_eq!(list.files.len(), 2);
        assert_eq!(list.outside.len(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn backslash_is_a_name_on_unix() {
        let dir = tempfile::tempdir().unwrap();
        let list = FileList::parse(b"a\\b.sh\n", dir.path()).unwrap();
        assert!(list.contains("a\\b.sh") && !list.contains("a/b.sh"));
    }
}
