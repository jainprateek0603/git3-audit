//! File discovery: safe walker (`ignore` crate) and tree facts such as bare
//! repositories (arch §6.1). Never follows symlinks; regular files only.
//! `--files-from` narrows the walk to a list ([`FileList`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ignore::{DirEntry, ParallelVisitor, ParallelVisitorBuilder, WalkBuilder, WalkState};

use crate::Error;

mod list;

pub use list::FileList;

/// Default per-file size cap (arch §5.3).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 2 << 20;

/// Name of the project-specific ignore file (gitignore syntax).
pub const IGNORE_FILE: &str = ".git3-audit-ignore";

#[derive(Debug, Clone)]
pub struct DiscoverOptions {
    pub max_file_bytes: u64,
    /// Honour the user's global git excludes (off: results would depend on the machine).
    pub global_gitignore: bool,
    /// Scan `.git/hooks/` of the scan root (other `.git` contents stay pruned).
    pub include_git_hooks: bool,
    /// `--files-from`: only these files.
    pub only: Option<FileList>,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        DiscoverOptions {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            global_gitignore: false,
            include_git_hooks: false,
            only: None,
        }
    }
}

/// A file selected for loading.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileCandidate {
    /// Repo-relative path with `/` separators.
    pub rel: String,
    /// Path to open.
    pub abs: PathBuf,
    /// Size at walk time (checked again on read).
    pub len: u64,
}

/// `root` relative to the repository that contains it: empty, or a path with
/// `/` separators that ends in one. The repository root is the nearest folder
/// with a `.git` entry; without one, `root` counts as the repository.
pub fn path_in_repo(root: &Path) -> String {
    let Ok(abs) = root.canonicalize() else {
        return String::new();
    };
    let Some(top) = abs
        .ancestors()
        .find(|d| d.join(".git").symlink_metadata().is_ok())
    else {
        return String::new();
    };
    abs.strip_prefix(top)
        .into_iter()
        .flat_map(Path::components)
        .map(|c| format!("{}/", c.as_os_str().to_string_lossy()))
        .collect()
}

/// `path` relative to `root` with `/`, if it is below it.
pub(crate) fn rel_to_root(root: &Path, path: &Path) -> Option<String> {
    let (root, path) = (root.canonicalize().ok()?, path.canonicalize().ok()?);
    path.starts_with(&root).then(|| rel_string(&root, &path))
}

/// Facts about the tree itself, not about one file's text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TreeFact {
    /// A directory with `HEAD`, `objects/` and `refs/` not named `.git` (G3602).
    BareRepo { rel: String },
}

/// Why an entry was not selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WalkSkip {
    Symlink,
    /// FIFO, socket, device.
    Special,
    TooLarge,
    /// Walker error (permission, loop, vanished entry).
    Error,
    /// Listed in `--files-from`, but not in the tree (a deleted file).
    Missing,
    /// Listed, but a folder, e.g. a submodule.
    Directory,
    /// Listed, but an ignore file or the walk leaves it out.
    Excluded,
    /// Listed, but not below the scan root.
    Outside,
}

impl WalkSkip {
    pub fn as_str(self) -> &'static str {
        match self {
            WalkSkip::Symlink => "symlink",
            WalkSkip::Special => "special-file",
            WalkSkip::TooLarge => "too-large",
            WalkSkip::Error => "walk-error",
            WalkSkip::Missing => "missing",
            WalkSkip::Directory => "directory",
            WalkSkip::Excluded => "excluded",
            WalkSkip::Outside => "outside-root",
        }
    }
}

#[derive(Debug, Default)]
pub struct Discovery {
    /// Sorted by `rel`.
    pub files: Vec<FileCandidate>,
    /// Sorted.
    pub tree_facts: Vec<TreeFact>,
    pub skipped: BTreeMap<WalkSkip, usize>,
}

/// Walk `root` and return candidate files.
pub fn walk(root: &Path, opts: &DiscoverOptions) -> Result<Discovery, Error> {
    let meta = std::fs::metadata(root).map_err(|source| Error::Io {
        path: root.to_path_buf(),
        source,
    })?;
    if !meta.is_dir() {
        return Err(Error::Usage(format!("{}: not a directory", root.display())));
    }

    let facts: Arc<Mutex<Vec<TreeFact>>> = Arc::default();
    let bare_dirs: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let filter_root = root.to_path_buf();
    let include_hooks = opts.include_git_hooks;
    let only = opts.only.clone();
    let (f_facts, f_bare) = (Arc::clone(&facts), Arc::clone(&bare_dirs));

    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .parents(false)
        .ignore(false)
        .git_ignore(true)
        .git_exclude(true)
        .git_global(opts.global_gitignore)
        .require_git(false)
        .follow_links(false)
        .add_custom_ignore_filename(IGNORE_FILE)
        .filter_entry(move |e| {
            let path = e.path();
            if e.depth() == 0 {
                return true;
            }
            let is_dir = e.file_type().is_some_and(|t| t.is_dir());
            if path.file_name().is_some_and(|n| n == ".git") {
                // Repo internals and gitlink files. Only the root's hooks opt in.
                return include_hooks && is_dir && path.parent() == Some(filter_root.as_path());
            }
            if let Ok(rel) = path.strip_prefix(&filter_root)
                && rel
                    .components()
                    .next()
                    .is_some_and(|c| c.as_os_str() == ".git")
            {
                // inside the root .git (only reachable with include_hooks)
                return rel
                    .components()
                    .nth(1)
                    .is_some_and(|c| c.as_os_str() == "hooks");
            }
            if is_dir
                && let Some(list) = &only
                && !list.has_dir(&rel_string(&filter_root, path))
            {
                return false;
            }
            if is_dir {
                let bare = f_bare.lock().expect("bare lock");
                if path.file_name().is_some_and(|n| n == "objects")
                    && path.parent().is_some_and(|p| bare.iter().any(|b| b == p))
                {
                    return false; // object store of a bare repo: binary, huge
                }
                drop(bare);
                if looks_bare(path) {
                    f_bare.lock().expect("bare lock").push(path.to_path_buf());
                    f_facts
                        .lock()
                        .expect("facts lock")
                        .push(TreeFact::BareRepo {
                            rel: rel_string(&filter_root, path),
                        });
                }
            }
            true
        });

    // Parallel walk: each worker keeps its own batch, merged at the end.
    let max = opts.max_file_bytes;
    let batches: Batches = Mutex::default();
    builder.threads(0).build_parallel().visit(&mut Collector {
        root,
        max,
        only: opts.only.as_ref(),
        batches: &batches,
    });
    let mut out = Discovery::default();
    let mut reached = BTreeSet::new();
    for batch in batches.into_inner().expect("batches lock") {
        out.files.extend(batch.files);
        reached.extend(batch.reached);
        for (k, n) in batch.skipped {
            *out.skipped.entry(k).or_default() += n;
        }
    }
    if let Some(list) = &opts.only {
        for key in list.files.difference(&reached) {
            let skip = match root.join(key).symlink_metadata() {
                Ok(m) if m.is_dir() => WalkSkip::Directory,
                Ok(_) => WalkSkip::Excluded,
                Err(_) => WalkSkip::Missing,
            };
            *out.skipped.entry(skip).or_default() += 1;
        }
        if !list.outside.is_empty() {
            out.skipped.insert(WalkSkip::Outside, list.outside.len());
        }
    }
    out.files.sort();
    out.tree_facts = std::mem::take(&mut *facts.lock().expect("facts lock"));
    out.tree_facts.sort();
    Ok(out)
}

type Batches = Mutex<Vec<Batch>>;

/// What one worker found.
#[derive(Default)]
struct Batch {
    files: Vec<FileCandidate>,
    skipped: BTreeMap<WalkSkip, usize>,
    /// Keys of the listed files the walk came to, selected or not.
    reached: Vec<String>,
}

struct Collector<'a> {
    root: &'a Path,
    max: u64,
    only: Option<&'a FileList>,
    batches: &'a Batches,
}

impl<'s> ParallelVisitorBuilder<'s> for Collector<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(Worker {
            root: self.root,
            max: self.max,
            only: self.only,
            batches: self.batches,
            batch: Batch::default(),
        })
    }
}

struct Worker<'a> {
    root: &'a Path,
    max: u64,
    only: Option<&'a FileList>,
    batches: &'a Batches,
    batch: Batch,
}

impl ParallelVisitor for Worker<'_> {
    fn visit(&mut self, entry: Result<DirEntry, ignore::Error>) -> WalkState {
        if let (Some(list), Ok(e)) = (self.only, &entry)
            && e.file_type().is_some_and(|t| !t.is_dir())
        {
            match list.key_of(&rel_string(self.root, e.path())) {
                Some(key) => self.batch.reached.push(key),
                None => return WalkState::Continue,
            }
        }
        match select(entry, self.root, self.max) {
            Some(Ok(c)) => self.batch.files.push(c),
            Some(Err(s)) => *self.batch.skipped.entry(s).or_default() += 1,
            None => {}
        }
        WalkState::Continue
    }
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        let batch = std::mem::take(&mut self.batch);
        if let Ok(mut b) = self.batches.lock() {
            b.push(batch);
        }
    }
}

/// One walker entry → candidate, skip reason, or nothing (directories).
fn select(
    entry: Result<DirEntry, ignore::Error>,
    root: &Path,
    max: u64,
) -> Option<Result<FileCandidate, WalkSkip>> {
    let Ok(entry) = entry else {
        return Some(Err(WalkSkip::Error));
    };
    let ft = entry.file_type()?; // None: stdin, not produced by a directory walk
    if ft.is_dir() {
        return None;
    }
    if ft.is_symlink() {
        return Some(Err(WalkSkip::Symlink));
    }
    if !ft.is_file() {
        return Some(Err(WalkSkip::Special));
    }
    let Ok(meta) = entry.metadata() else {
        return Some(Err(WalkSkip::Error));
    };
    if meta.len() > max {
        return Some(Err(WalkSkip::TooLarge));
    }
    Some(Ok(FileCandidate {
        rel: rel_string(root, entry.path()),
        len: meta.len(),
        abs: entry.into_path(),
    }))
}

/// `HEAD` file + `objects/` + `refs/` (refs may be a file under reftable).
fn looks_bare(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").exists()
}

/// Repo-relative, `/`-separated. Non-UTF-8 names are decoded lossily.
fn rel_string(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (p, body) in files {
            let path = dir.path().join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        dir
    }

    fn rels(d: &Discovery) -> Vec<&str> {
        d.files.iter().map(|f| f.rel.as_str()).collect()
    }

    #[test]
    fn hidden_dirs_are_walked_and_git_is_pruned() {
        let dir = tree(&[
            (".github/workflows/ci.yml", "on: push"),
            (".husky/pre-commit", "npm test"),
            (".git/config", "[core]"),
            (".git/hooks/pre-push", "exit 0"),
            ("sub/.git", "gitdir: ../.git/modules/sub"),
            ("sub/run.sh", "git init"),
        ]);
        let d = walk(dir.path(), &DiscoverOptions::default()).unwrap();
        assert_eq!(
            rels(&d),
            [
                ".github/workflows/ci.yml",
                ".husky/pre-commit",
                "sub/run.sh"
            ]
        );
    }

    #[test]
    fn include_git_hooks_opts_into_root_hooks_only() {
        let dir = tree(&[
            (".git/config", "x"),
            (".git/hooks/pre-push", "exit 0"),
            ("a.sh", ""),
        ]);
        let opts = DiscoverOptions {
            include_git_hooks: true,
            ..Default::default()
        };
        let d = walk(dir.path(), &opts).unwrap();
        assert_eq!(rels(&d), [".git/hooks/pre-push", "a.sh"]);
    }

    #[test]
    fn gitignore_and_custom_ignore_honoured_without_a_repo() {
        let dir = tree(&[
            (".gitignore", "build/\n"),
            (IGNORE_FILE, "vendor/\n"),
            ("build/x.sh", ""),
            ("vendor/y.sh", ""),
            ("z.sh", ""),
        ]);
        let d = walk(dir.path(), &DiscoverOptions::default()).unwrap();
        assert_eq!(rels(&d), [IGNORE_FILE, ".gitignore", "z.sh"]);
    }

    #[test]
    fn size_cap_counts_skips() {
        let dir = tree(&[("big.sh", "0123456789"), ("small.sh", "1")]);
        let opts = DiscoverOptions {
            max_file_bytes: 5,
            ..Default::default()
        };
        let d = walk(dir.path(), &opts).unwrap();
        assert_eq!(rels(&d), ["small.sh"]);
        assert_eq!(d.skipped[&WalkSkip::TooLarge], 1);
    }

    #[test]
    fn bare_repo_is_a_tree_fact_and_its_objects_are_skipped() {
        let dir = tree(&[
            ("fixtures/remote.git/HEAD", "ref: refs/heads/main\n"),
            ("fixtures/remote.git/objects/ab/cdef", "blob"),
            ("fixtures/remote.git/refs/heads/main", "0000\n"),
            ("fixtures/remote.git/hooks/post-receive", "git log"),
        ]);
        let d = walk(dir.path(), &DiscoverOptions::default()).unwrap();
        assert_eq!(
            d.tree_facts,
            [TreeFact::BareRepo {
                rel: "fixtures/remote.git".into()
            }]
        );
        assert!(!rels(&d).iter().any(|r| r.contains("/objects/")));
        assert!(rels(&d).contains(&"fixtures/remote.git/hooks/post-receive"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        let dir = tree(&[("real/a.sh", "")]);
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real/a.sh"), dir.path().join("l.sh")).unwrap();
        let d = walk(dir.path(), &DiscoverOptions::default()).unwrap();
        assert_eq!(rels(&d), ["real/a.sh"]);
        assert_eq!(d.skipped[&WalkSkip::Symlink], 2);
    }

    #[test]
    fn a_list_narrows_the_walk() {
        let dir = tree(&[
            (".gitignore", "build/\n"),
            (".git/config", "x"),
            ("a.sh", ""),
            ("b.sh", ""),
            ("big.sh", "0123456789"),
            ("big2.sh", "0123456789"),
            ("build/x.sh", ""),
            ("ci/deep/c.sh", ""),
            ("ci/d.sh", ""),
        ]);
        let list =
            "a.sh\nci/deep/c.sh\nbig.sh\nbuild/x.sh\nci\ngone.sh\n.git/config\n../o.sh\na.sh:x\n";
        let opts = DiscoverOptions {
            max_file_bytes: 5,
            only: Some(FileList::parse(list.as_bytes(), dir.path()).unwrap()),
            ..Default::default()
        };
        let d = walk(dir.path(), &opts).unwrap();
        assert_eq!(rels(&d), ["a.sh", "ci/deep/c.sh"]);
        let n = |s| d.skipped.get(&s).copied().unwrap_or_default();
        assert_eq!(n(WalkSkip::TooLarge), 1, "big2.sh is not listed");
        assert_eq!(n(WalkSkip::Excluded), 2, "gitignored, .git");
        assert_eq!(n(WalkSkip::Directory), 1);
        assert_eq!(n(WalkSkip::Missing), 2, "gone.sh, a.sh:x");
        assert_eq!(n(WalkSkip::Outside), 1);
    }

    /// The report shows the name on disk, whatever the list writes.
    #[cfg(windows)]
    #[test]
    fn listed_names_ignore_case_on_windows() {
        let dir = tree(&[("Ci/A.sh", "")]);
        let opts = DiscoverOptions {
            only: Some(FileList::parse(b"cI\\a.SH", dir.path()).unwrap()),
            ..Default::default()
        };
        assert_eq!(rels(&walk(dir.path(), &opts).unwrap()), ["Ci/A.sh"]);
    }

    #[cfg(unix)]
    #[test]
    fn listed_symlinks_are_not_followed() {
        let dir = tree(&[("real/a.sh", "")]);
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("real/a.sh"), dir.path().join("l.sh")).unwrap();
        let opts = DiscoverOptions {
            only: Some(FileList::parse(b"l.sh\nlink/a.sh\n", dir.path()).unwrap()),
            ..Default::default()
        };
        let d = walk(dir.path(), &opts).unwrap();
        assert!(d.files.is_empty());
        assert_eq!(d.skipped[&WalkSkip::Symlink], 1);
        assert_eq!(d.skipped[&WalkSkip::Excluded], 1);
    }

    #[test]
    fn root_must_be_a_directory() {
        let dir = tree(&[("f", "")]);
        assert!(matches!(
            walk(&dir.path().join("f"), &DiscoverOptions::default()),
            Err(Error::Usage(_))
        ));
        assert!(matches!(
            walk(&dir.path().join("nope"), &DiscoverOptions::default()),
            Err(Error::Io { .. })
        ));
    }
}
