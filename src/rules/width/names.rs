//! Which names hold an object ID: `sha`, `headSha`, `commit_id`, `oid`, ….

/// How sure a name is about Git object IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Oid {
    /// `commit_sha`, `oid`, `rev`.
    Strong,
    /// `hash`, `sha1`: often the digest of something else, so the file must
    /// mention Git.
    Weak,
}

/// Words that make a name something other than one object ID.
const OTHER: &[&str] = &[
    "message",
    "msg",
    "subject",
    "author",
    "committer",
    "email",
    "title",
    "body",
    "date",
    "time",
    "timestamp",
    "count",
    "url",
    "uri",
    "path",
    "branch",
    "short",
    "abbrev",
    "abbreviated",
    "length",
    "len",
    "size",
    "text",
    "line",
    "log",
    "info",
    "type",
    "status",
    "state",
    "desc",
    "description",
    "password",
    "passwd",
    "secret",
    "token",
    "key",
    "salt",
    "user",
    "sha224",
    "sha256",
    "sha384",
    "sha512",
    "md5",
    "crc",
    "hmac",
    "map",
    "table",
    "index",
    "prefix",
    "suffix",
    "name",
    "num",
    "number",
    "range",
    "list",
    "algo",
    "algorithm",
    "func",
    "function",
];

/// Words next to `commit` or `rev` that keep it an ID (`new_commit`).
const NEUTRAL: &[&str] = &[
    "git", "github", "id", "head", "base", "merge", "parent", "new", "old", "from", "to", "start",
    "end", "last", "first", "current", "cur", "target", "source", "src", "dst", "before", "after",
    "latest", "upstream", "tip", "root", "full", "expected", "actual", "remote", "local", "this",
    "ci", "build", "the", "previous", "prev", "next",
];

/// First parts of compound words (`headsha`, `commitid`).
const COMPOUND: &[&str] = &[
    "git", "head", "base", "commit", "tree", "blob", "new", "old", "merge", "parent", "object",
    "src", "dst", "from", "to", "tag", "full", "rev", "ref", "hex", "bin",
];

/// Lower-case words of an identifier: `headSHA1`, `HEAD_SHA1` → head, sha1.
pub(super) fn words(name: &str) -> Vec<String> {
    let c: Vec<char> = name.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (i, &x) in c.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| c[p]);
        let next = c.get(i + 1);
        let starts = x.is_uppercase()
            && prev.is_some_and(|p| {
                p.is_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_uppercase()
                        && next.is_some_and(|n| n.is_lowercase())
                        // `SHAs`, `commitIDs`
                        && !(next == Some(&'s') && c.get(i + 2).is_none_or(|n| !n.is_lowercase())))
            });
        if (starts || !x.is_alphanumeric()) && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if x.is_alphanumeric() {
            cur.extend(x.to_lowercase());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Does `name` hold one object ID? Plurals are lists: `len(commits) == 40`
/// counts them.
pub(super) fn oid_name(name: &str) -> Option<Oid> {
    if name.len() > 80 {
        return None;
    }
    let ws = words(name);
    if ws.iter().any(|w| OTHER.contains(&w.as_str())) {
        return None;
    }
    let has = |w: &str| ws.iter().any(|x| x == w);
    let id = has("id") || has("hash") || has("sha1");
    let compound = |w: &String| {
        ["sha", "sha1", "oid", "hash", "id"].iter().any(|end| {
            w.strip_suffix(end)
                .is_some_and(|start| COMPOUND.contains(&start))
        })
    };
    if has("sha")
        || has("oid")
        || ws.iter().any(compound)
        || (id
            && ["object", "commit", "tree", "blob", "git", "rev"]
                .iter()
                .any(|w| has(w)))
    {
        return Some(Oid::Strong);
    }
    if has("hash") || has("sha1") {
        return Some(Oid::Weak);
    }
    let core = |w: &str| matches!(w, "commit" | "rev" | "revision");
    let alone =
        ws.iter().any(|w| core(w)) && ws.iter().all(|w| core(w) || NEUTRAL.contains(&w.as_str()));
    alone.then_some(if has("commit") {
        Oid::Strong
    } else {
        Oid::Weak
    })
}

/// Does a file talk about Git? A `github.com` import or licence link says
/// nothing about that.
pub(super) fn mentions_git(rel: &str, text: &str) -> bool {
    let found = |t: &str| {
        let t = t.to_ascii_lowercase();
        let b = t.as_bytes();
        t.match_indices("git").any(|(i, _)| {
            let rest = &t[i + 3..];
            let host = ["hub.com", "lab.com", "hub.io", "book"];
            !i.checked_sub(1).is_some_and(|p| b[p].is_ascii_alphabetic())
                && !host.iter().any(|h| rest.starts_with(h))
        })
    };
    found(rel) || found(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_words() {
        assert_eq!(words("headSHA1"), ["head", "sha1"]);
        assert_eq!(words("SHAValue"), ["sha", "value"]);
        assert_eq!(words("$GITHUB_SHA"), ["github", "sha"]);
        assert_eq!(words("commitIDs"), ["commit", "ids"]);
    }

    #[test]
    fn names() {
        for n in [
            "sha",
            "headSha",
            "GITHUB_SHA",
            "oid",
            "commit",
            "new_commit",
            "commitId",
            "headsha",
            "hexsha",
            "objectId",
            "tree_hash",
            "commit_sha1",
            "CommitSHA",
            "object_id",
        ] {
            assert_eq!(oid_name(n), Some(Oid::Strong), "{n}");
        }
        for n in ["hash", "sha1", "rev", "file_hash", "revision"] {
            assert_eq!(oid_name(n), Some(Oid::Weak), "{n}");
        }
        for n in [
            "preview",
            "previous",
            "void",
            "android",
            "shape",
            "share",
            "commits",
            "shas",
            "commit_message",
            "commitAuthor",
            "sha256",
            "password_hash",
            "hash_size",
            "reviewer",
            "short_sha",
            "commit_count",
            "commit_kind",
            "hashes",
        ] {
            assert_eq!(oid_name(n), None, "{n}");
        }
    }

    #[test]
    fn git_context() {
        assert!(mentions_git("a.py", "x = '.git/config'"));
        assert!(mentions_git("lib/git/a.py", ""));
        assert!(!mentions_git("a.go", "import \"github.com/x/y\" // digit"));
    }
}
