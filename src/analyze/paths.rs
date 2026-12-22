//! Git-dir path normalisation (arch §6.3): many spellings of "a file inside
//! the git dir" → `git_rel` (`HEAD`, `refs/heads/main`, …).
//!
//! Roots: `.git`, `./.git`, `*/.git`; `$GIT_DIR`, `${GIT_DIR}`,
//! `${GIT_DIR:-.git}`; `$(git rev-parse --git-dir|--git-common-dir|
//! --absolute-git-dir)` and backtick forms; `$(git rev-parse --git-path X)`,
//! which yields `X` itself.

use super::Word;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathExpr {
    /// As written (static text, else the raw source without outer quotes).
    pub raw: String,
    /// Path inside the git dir; `Some("")` is the git dir itself.
    pub git_rel: Option<String>,
    /// Contains an expansion (outside the recognised root).
    pub dynamic: bool,
}

impl PathExpr {
    pub fn from_word(w: &Word) -> PathExpr {
        let raw = w.display().to_string();
        let (git_rel, rest_dynamic) = match git_rel(&raw) {
            Some(r) => {
                let d = r.contains('$') || r.contains('`');
                (Some(r), d)
            }
            None => (None, w.text.is_none()),
        };
        PathExpr {
            raw,
            git_rel,
            dynamic: rest_dynamic,
        }
    }
}

const ONLY_IN_GIT_DIR: &[&str] = &[
    "packed-refs",
    "ORIG_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "BISECT_EXPECTED_REV",
];

const REV_PARSE_DIRS: &[&str] = &["--git-dir", "--git-common-dir", "--absolute-git-dir"];

/// Path inside the git dir, if `p` is spelled relative to one.
pub fn git_rel(p: &str) -> Option<String> {
    // `"${GIT_DIR}"/x` and `"$GIT_DIR/x"` are the same path
    let unquoted: String = p
        .trim()
        .chars()
        .filter(|c| *c != '"' && *c != '\'')
        .collect();
    let p = unquoted.as_str();
    // $(git rev-parse --git-path X) / `git rev-parse --git-path X`
    if let Some((inner, rest)) = substitution(p) {
        let words: Vec<&str> = inner
            .split_whitespace()
            .map(|w| w.trim_matches(['"', '\'']))
            .collect();
        if words.first() == Some(&"git") && words.contains(&"rev-parse") {
            if let Some(k) = words.iter().position(|w| *w == "--git-path") {
                let x = words.get(k + 1)?;
                return Some(clean(&format!("{x}{rest}")));
            }
            if words.iter().any(|w| REV_PARSE_DIRS.contains(w)) {
                return Some(clean(rest));
            }
        }
        // other substitutions (`--show-toplevel`): fall through to `.git` below
    }
    // $GIT_DIR, ${GIT_DIR}, ${GIT_DIR:-.git}
    for root in ["$GIT_DIR", "${GIT_DIR}"] {
        if let Some(rest) = p.strip_prefix(root)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return Some(clean(rest));
        }
    }
    if let Some(r) = p.strip_prefix("${GIT_DIR:")
        && let Some(close) = r.find('}')
    {
        return Some(clean(&r[close + 1..]));
    }
    if let Some(r) = named_root(p) {
        return Some(r);
    }
    // .git as a path component (not .github, .gitignore, foo.git)
    let comps: Vec<&str> = p.split(['/', '\\']).collect();
    let k = comps.iter().position(|c| *c == ".git")?;
    Some(clean(&comps[k + 1..].join("/")))
}

/// Variables whose name says they hold the git dir (`$gitdir/HEAD`,
/// `${git_common_dir}/refs`), and `$any/packed-refs` or `$any/ORIG_HEAD`,
/// names that only occur in one.
fn named_root(p: &str) -> Option<String> {
    let r = p.strip_prefix('$')?;
    let r = r.strip_prefix('{').unwrap_or(r);
    let end = r.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
    let (name, rest) = r.split_at(end);
    let rest = rest.strip_prefix('}').unwrap_or(rest);
    if name.is_empty() || !rest.starts_with('/') {
        return None;
    }
    let rel = clean(rest);
    let name: String = name.to_ascii_lowercase().replace('_', "");
    (matches!(
        name.as_str(),
        "gitdir" | "gitcommondir" | "commongitdir" | "gitrepopath" | "dotgit"
    ) || ONLY_IN_GIT_DIR.contains(&rel.as_str()))
    .then_some(rel)
}

/// `$(…)rest` or `` `…`rest `` at the start of `p` → (inner, rest).
fn substitution(p: &str) -> Option<(&str, &str)> {
    if let Some(r) = p.strip_prefix("$(") {
        let mut depth = 1usize;
        for (i, c) in r.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some((&r[..i], &r[i + 1..]));
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    let r = p.strip_prefix('`')?;
    let close = r.find('`')?;
    Some((&r[..close], &r[close + 1..]))
}

/// Strip quotes and `./`, collapse `//`, drop leading/trailing `/`.
fn clean(rest: &str) -> String {
    let s: String = rest.chars().filter(|c| *c != '"' && *c != '\'').collect();
    s.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings() {
        let cases = [
            (".git/HEAD", Some("HEAD")),
            ("./.git/refs/heads/main", Some("refs/heads/main")),
            ("repo/.git//objects/", Some("objects")),
            ("$ROOT/.git/config", Some("config")),
            (".git", Some("")),
            ("$GIT_DIR/MERGE_HEAD", Some("MERGE_HEAD")),
            ("\"${GIT_DIR}\"/hooks/pre-commit", Some("hooks/pre-commit")),
            ("${GIT_DIR:-.git}/packed-refs", Some("packed-refs")),
            ("$(git rev-parse --git-dir)/HEAD", Some("HEAD")),
            (
                "`git rev-parse --git-common-dir`/refs/tags",
                Some("refs/tags"),
            ),
            (
                "$(git rev-parse --git-path hooks)/pre-push",
                Some("hooks/pre-push"),
            ),
            ("$(git rev-parse --show-toplevel)/x", None),
            ("$(git rev-parse --show-toplevel)/.git/HEAD", Some("HEAD")),
            (".github/workflows/ci.yml", None),
            (".gitignore", None),
            ("foo.git/HEAD", None),
            ("$GIT_DIRX/HEAD", None),
            ("$gitdir/HEAD", Some("HEAD")),
            ("${git_common_dir}/refs/$r", Some("refs/$r")),
            ("\"$__git_repo_path\"/REVERT_HEAD", Some("REVERT_HEAD")),
            ("$g/CHERRY_PICK_HEAD", Some("CHERRY_PICK_HEAD")),
            ("$g/HEAD", None),
            ("$remote/HEAD", None),
            ("$gitdir_new/HEAD", None),
            ("$gitdir/../HEAD.txt", Some("../HEAD.txt")),
        ];
        for (p, want) in cases {
            assert_eq!(git_rel(p).as_deref(), want, "{p}");
        }
    }

    #[test]
    fn path_expr_dynamic_flag() {
        let w = |text: Option<&str>, raw: &str| Word {
            text: text.map(String::from),
            raw: raw.into(),
            span: 0..raw.len(),
        };
        let p = PathExpr::from_word(&w(None, "\"$GIT_DIR/refs/heads/$b\""));
        assert_eq!(p.git_rel.as_deref(), Some("refs/heads/$b"));
        assert!(p.dynamic);
        let p = PathExpr::from_word(&w(None, "\"$GIT_DIR/HEAD\""));
        assert!(!p.dynamic, "root is the only expansion");
        let p = PathExpr::from_word(&w(Some("out.txt"), "out.txt"));
        assert_eq!((p.git_rel, p.dynamic), (None, false));
    }
}
