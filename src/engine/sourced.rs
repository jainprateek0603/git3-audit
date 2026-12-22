//! Settings a shell script inherits from the files it sources.
//!
//! Test suites keep `git config --global safe.bareRepository all`, exported
//! `GIT_DEFAULT_HASH` or the helper that creates the server repository in a
//! shared `testlib.sh`. Without reading it, rules about Git's defaults would
//! report every script that sources it. Only files inside the scan root are
//! read, through the same loader as scanned files, and only as text.

use std::cell::OnceCell;
use std::path::{Component, Path};

use crate::classify::FileKind;
use crate::source::Source;

/// Files read per script, and how deep `source` is followed.
const MAX_FILES: usize = 16;
const MAX_DEPTH: usize = 4;

/// What the sourced files set.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Inherited {
    /// `init.defaultBranch` set globally.
    pub branch: bool,
    /// `GIT_DEFAULT_HASH` or `init.defaultObjectFormat` set.
    pub object_format: bool,
    /// `safe.bareRepository=all` set globally.
    pub bare_allowed: bool,
    /// Runs `git init --bare`: a helper creates the remote.
    pub makes_bare: bool,
}

/// Lazily read: most units have no event that needs it.
pub struct Sourced<'a> {
    /// Scan root; `None` for in-memory text.
    root: Option<&'a Path>,
    rel: &'a str,
    kind: FileKind,
    text: &'a str,
    max: u64,
    cell: OnceCell<Inherited>,
}

impl<'a> Sourced<'a> {
    pub fn new(
        root: Option<&'a Path>,
        rel: &'a str,
        kind: FileKind,
        text: &'a str,
        max: u64,
    ) -> Self {
        Sourced {
            root,
            rel,
            kind,
            text,
            max,
            cell: OnceCell::new(),
        }
    }

    pub fn get(&self) -> Inherited {
        *self.cell.get_or_init(|| {
            let mut out = Inherited::default();
            if let (Some(root), FileKind::Shell { .. }) = (self.root, self.kind) {
                let mut seen = vec![self.rel.to_string()];
                follow(root, self.rel, self.text, self.max, 0, &mut seen, &mut out);
            }
            out
        })
    }
}

fn follow(
    root: &Path,
    rel: &str,
    text: &str,
    max: u64,
    depth: usize,
    seen: &mut Vec<String>,
    out: &mut Inherited,
) {
    if depth >= MAX_DEPTH {
        return;
    }
    for tail in text.lines().filter_map(operand) {
        if seen.len() > MAX_FILES {
            return;
        }
        let Some((found, source)) = candidates(rel, &tail)
            .into_iter()
            .find_map(|c| load(root, &c, max).map(|s| (c, s)))
        else {
            continue;
        };
        if seen.contains(&found) {
            continue;
        }
        seen.push(found.clone());
        source.text.lines().for_each(|l| read_line(l, out));
        follow(root, &found, &source.text, max, depth + 1, seen, out);
    }
}

/// Static tail of the path in `. path` or `source path`: `./lib.sh`,
/// `"$(dirname "$0")/lib.sh"` → `lib.sh`, `"$ROOT"/ci/lib.sh` → `ci/lib.sh`.
fn operand(line: &str) -> Option<String> {
    let line = line.trim();
    let arg = line
        .strip_prefix(". ")
        .or_else(|| line.strip_prefix("source "))?
        .trim_start();
    let plain: String = arg.chars().filter(|c| !matches!(c, '"' | '\'')).collect();
    let rest = after_expansion(&plain)?;
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '#'))
        .unwrap_or(rest.len());
    let tail = rest[..end].trim_start_matches('/');
    (!tail.is_empty() && !tail.contains(['$', '`', '*'])).then(|| tail.to_string())
}

/// `s` without one leading `$(…)`, `${…}` or `$name`; absolute paths are out.
fn after_expansion(s: &str) -> Option<&str> {
    let Some(r) = s.strip_prefix('$') else {
        return (!s.starts_with(['/', '~', '`'])).then_some(s);
    };
    let (open, close) = match r.as_bytes().first()? {
        b'(' => ('(', ')'),
        b'{' => ('{', '}'),
        _ => {
            let end = r
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(r.len());
            return Some(&r[end..]);
        }
    };
    let mut depth = 0usize;
    for (i, c) in r.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(&r[i + 1..]);
            }
        }
    }
    None
}

/// `tail` seen from the script's directory and from each parent up to the
/// root (a variable such as `$ROOT` can name any of them), nearest first.
fn candidates(rel: &str, tail: &str) -> Vec<String> {
    let mut dir: Vec<&str> = rel.split('/').collect();
    let mut out = Vec::new();
    while dir.pop().is_some() {
        let mut parts = dir.clone();
        let inside = tail.split('/').all(|c| match c {
            "" | "." => true,
            ".." => parts.pop().is_some(),
            c => {
                parts.push(c);
                true
            }
        });
        if inside {
            out.push(parts.join("/"));
        }
    }
    out
}

/// Load a file below `root`; no symlink on the way (T1), size-capped.
fn load(root: &Path, rel: &str, max: u64) -> Option<Source> {
    let rel = Path::new(rel);
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let mut p = root.to_path_buf();
    for c in rel.components() {
        p.push(c);
        if p.symlink_metadata().ok()?.file_type().is_symlink() {
            return None;
        }
    }
    if !p.is_file() {
        return None;
    }
    Source::load(&p, max).ok()
}

fn read_line(line: &str, out: &mut Inherited) {
    let line = line.trim();
    if line.starts_with('#') || !line.contains(['g', 'G']) {
        return;
    }
    let lower = line.to_ascii_lowercase();
    let global =
        lower.contains("git config") && ["--global", "--system"].iter().any(|s| lower.contains(s));
    if let Some((_, v)) = lower.split_once("safe.barerepository") {
        let v = v.trim_start_matches(['=', ' ', '"', '\'']);
        out.bare_allowed |= global && v.starts_with("all");
    }
    out.branch |= global && lower.contains("init.defaultbranch ");
    out.object_format |= (global && lower.contains("init.defaultobjectformat "))
        || line
            .trim_start_matches("export ")
            .starts_with("GIT_DEFAULT_HASH=");
    out.makes_bare |= lower.contains("git init") && lower.contains("--bare");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operands() {
        for (line, want) in [
            (". ./test-lib.sh", Some("./test-lib.sh")),
            (". \"$(dirname \"$0\")/testlib.sh\"", Some("testlib.sh")),
            (
                "  . \"$(cd \"$(dirname \"${BASH_SOURCE[0]}\")\" && pwd)/h.sh\"",
                Some("h.sh"),
            ),
            ("source \"${ROOT}\"/ci/lib.sh || exit 1", Some("ci/lib.sh")),
            (". \"$TEST_DIRECTORY/lib.sh\"; x", Some("lib.sh")),
            (". /etc/profile", None),
            (". $LIB", None),
            ("source ~/.bashrc", None),
            ("echo . x.sh", None),
        ] {
            assert_eq!(operand(line).as_deref(), want, "{line}");
        }
    }

    #[test]
    fn candidates_stay_inside_the_root() {
        assert_eq!(candidates("t/a.sh", "./lib.sh"), ["t/lib.sh", "lib.sh"]);
        assert_eq!(candidates("t/a.sh", "../lib.sh"), ["lib.sh"]);
        assert!(candidates("a.sh", "../lib.sh").is_empty());
    }

    #[test]
    fn lines() {
        let read = |t: &str| {
            let mut i = Inherited::default();
            t.lines().for_each(|l| read_line(l, &mut i));
            i
        };
        assert!(read("\tgit config --global safe.bareRepository all &&").bare_allowed);
        assert!(!read("git config --global safe.bareRepository explicit").bare_allowed);
        assert!(!read("# git config --global safe.bareRepository all").bare_allowed);
        assert!(read("GIT_DEFAULT_HASH=\"${X:-sha1}\"").object_format);
        assert!(!read("case \"$GIT_DEFAULT_HASH\" in").object_format);
        assert!(read("git config --global init.defaultBranch main").branch);
        assert!(!read("git config --global --get-regexp init").branch);
        assert!(read("  git init -q --bare \"$1.git\"").makes_bare);
    }
}
