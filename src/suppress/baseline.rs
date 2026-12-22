//! Baseline: the findings a project knows about (arch §6.6).
//!
//! `git3-audit baseline` writes them; `scan --baseline <file>` hides them and
//! reports only new ones. An entry has no line number, because the
//! fingerprint survives line moves; so moving code leaves the file as it is.
//! Several findings on equal lines have one entry each: when a file gains
//! one more of them, one is reported.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::rules::Finding;

/// Default file name of `git3-audit baseline`, in the scan root.
pub const BASELINE_FILE: &str = ".git3-audit-baseline.json";

const KIND: &str = "git3-audit-baseline";
const SCHEMA_VERSION: u32 = 1;

/// One known finding. The fingerprint already covers `path` and `code`; they
/// are there for people, for the order, and must match too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub code: String,
    pub fingerprint: String,
}

/// The two fields that say whether we can read the rest.
#[derive(Deserialize)]
struct Head {
    kind: Option<String>,
    schema_version: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(rename = "kind")]
    _kind: String,
    #[serde(rename = "schema_version")]
    _schema_version: u32,
    findings: Vec<Entry>,
}

/// A loaded baseline.
#[derive(Debug, Clone, Default)]
pub struct Baseline {
    /// Sorted, without duplicates.
    entries: Vec<Entry>,
    by_fingerprint: HashMap<String, usize>,
}

impl Baseline {
    pub fn new(findings: &[Finding]) -> Baseline {
        Baseline::from_entries(findings.iter().map(|f| Entry {
            path: f.path.clone(),
            code: f.code.to_string(),
            fingerprint: f.fingerprint.clone(),
        }))
    }

    fn from_entries(entries: impl IntoIterator<Item = Entry>) -> Baseline {
        let entries: BTreeSet<Entry> = entries.into_iter().collect();
        let entries: Vec<Entry> = entries.into_iter().collect();
        let by_fingerprint = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.fingerprint.clone(), i))
            .collect();
        Baseline {
            entries,
            by_fingerprint,
        }
    }

    pub fn load(path: &Path) -> Result<Baseline, Error> {
        let bytes = std::fs::read(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        Baseline::parse(&bytes).map_err(|e| Error::Usage(format!("{}: {e}", path.display())))
    }

    /// The error does not name the file.
    pub fn parse(bytes: &[u8]) -> Result<Baseline, String> {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let head: Head =
            serde_json::from_slice(bytes).map_err(|e| format!("not a git3-audit baseline: {e}"))?;
        if head.kind.as_deref() != Some(KIND) {
            return Err(format!(
                "not a git3-audit baseline: `\"kind\": \"{KIND}\"` is missing (write one with `git3-audit baseline`)"
            ));
        }
        match head.schema_version {
            Some(v) if v == u64::from(SCHEMA_VERSION) => {}
            Some(v) => {
                return Err(format!(
                    "baseline schema_version {v} is not supported, this git3-audit reads version {SCHEMA_VERSION}"
                ));
            }
            None => return Err("invalid baseline: schema_version is missing".into()),
        }
        let file: File =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid baseline: {e}"))?;
        let hex = |s: &str| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if let Some(e) = file.findings.iter().find(|e| !hex(&e.fingerprint)) {
            return Err(format!(
                "invalid baseline: fingerprint {:?} is not 32 lowercase hex digits",
                e.fingerprint
            ));
        }
        Ok(Baseline::from_entries(file.findings))
    }

    /// JSON, one line per entry, so that diffs and merges stay small.
    pub fn render(&self) -> String {
        let mut out = format!(
            "{{\n  \"kind\": \"{KIND}\",\n  \"schema_version\": {SCHEMA_VERSION},\n  \"findings\": ["
        );
        for (i, e) in self.entries.iter().enumerate() {
            out.push_str(if i == 0 { "\n    " } else { ",\n    " });
            out.push_str(&serde_json::to_string(e).expect("entry serialises"));
        }
        out.push_str(if self.entries.is_empty() {
            "]\n}\n"
        } else {
            "\n  ]\n}\n"
        });
        out
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Number of the entry for this finding.
    pub fn find(&self, f: &Finding) -> Option<usize> {
        let i = *self.by_fingerprint.get(&f.fingerprint)?;
        let e = &self.entries[i];
        (e.path == f.path && e.code == f.code).then_some(i)
    }

    /// Entries in `self` that `other` does not have.
    pub fn count_missing_in(&self, other: &Baseline) -> usize {
        self.entries
            .iter()
            .filter(|e| other.entries.binary_search(e).is_err())
            .count()
    }
}

/// Does `path` from a baseline no longer exist below `root`? The text is
/// untrusted: a path that leaves the tree is not looked up.
pub fn is_gone(root: &Path, path: &str) -> bool {
    let path = Path::new(path);
    !path.components().all(|c| matches!(c, Component::Normal(_)))
        || root
            .join(path)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::scan_text;

    fn entry(path: &str, fingerprint: &str) -> Entry {
        Entry {
            path: path.into(),
            code: "G3103".into(),
            fingerprint: fingerprint.into(),
        }
    }

    #[test]
    fn round_trip_is_sorted_and_survives_line_moves() {
        let a = Baseline::new(&scan_text("a.sh", "cat .git/HEAD\ncat .git/HEAD\n"));
        let b = Baseline::new(&scan_text(
            "a.sh",
            "\n\ncat .git/HEAD\n# x\ncat  .git/HEAD\n",
        ));
        assert_eq!(a.entries().len(), 2);
        assert_eq!(a.render(), b.render());
        let back = Baseline::parse(a.render().as_bytes()).unwrap();
        assert_eq!(back.entries(), a.entries());
        let crlf = format!("\u{feff}{}", a.render().replace('\n', "\r\n"));
        let back = Baseline::parse(crlf.as_bytes()).unwrap();
        assert_eq!(back.entries(), a.entries());
        let empty = Baseline::default().render();
        let back = Baseline::parse(empty.as_bytes()).unwrap();
        assert!(back.entries().is_empty());
    }

    #[test]
    fn matches_the_published_schema() {
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/schema/baseline-v1.json")).unwrap();
        for text in ["", "cat .git/HEAD\ncat .git/HEAD\n"] {
            let b = Baseline::new(&scan_text("a \"b\"\n.sh", text));
            let v = serde_json::from_str(&b.render()).unwrap();
            crate::report::json::validate(&schema, &schema, &v, "$").unwrap();
        }
    }

    #[test]
    fn a_merge_may_leave_duplicates() {
        let fp = "0".repeat(32);
        let b = Baseline::from_entries([entry("b", &fp), entry("a", &fp), entry("b", &fp)]);
        assert_eq!(b.entries().len(), 2);
    }

    #[test]
    fn path_and_code_must_match_too() {
        let f = scan_text("a.sh", "cat .git/HEAD\n").remove(0);
        let with = |path: &str| Baseline::from_entries([entry(path, &f.fingerprint)]);
        assert_eq!(with("a.sh").find(&f), Some(0));
        assert_eq!(with("b.sh").find(&f), None);
    }

    #[test]
    fn invalid_files_are_errors() {
        let err = |s: &str| Baseline::parse(s.as_bytes()).unwrap_err();
        assert!(err("").contains("not a git3-audit baseline"));
        assert!(err("<<<<<<< ours").contains("not a git3-audit baseline"));
        assert!(err("[]").contains("not a git3-audit baseline"));
        // The JSON report also has `schema_version` and `findings`.
        assert!(err(r#"{"schema_version":1,"findings":[]}"#).contains("`git3-audit baseline`"));
        let file = |version: &str, rest: &str| {
            format!(r#"{{"kind":"git3-audit-baseline",{version}"findings":[{rest}]}}"#)
        };
        let v1 = r#""schema_version":1,"#;
        assert!(Baseline::parse(file(v1, "").as_bytes()).is_ok());
        assert!(err(&file(r#""schema_version":2,"#, "")).contains("version 2 is not supported"));
        assert!(err(&file("", "")).contains("schema_version is missing"));
        assert!(err(&file(v1, r#"{"path":"a"}"#)).contains("missing field"));
        let bad = r#"{"path":"a","code":"G3103","fingerprint":"XYZ"}"#;
        assert!(err(&file(v1, bad)).contains("32 lowercase hex"));
        assert!(Baseline::parse(b"\xff\xfe{\0}\0").is_err());
    }

    #[test]
    fn paths_outside_the_tree_are_not_looked_up() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.sh"), "").unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        assert!(!is_gone(dir.path(), "a.sh"));
        assert!(is_gone(dir.path(), "b.sh"));
        assert!(is_gone(&sub, "../a.sh"));
        let absolute = dir.path().join("a.sh");
        assert!(is_gone(dir.path(), &absolute.to_string_lossy()));
    }
}
