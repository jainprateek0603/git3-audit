//! File discovery: safe walker (`ignore` crate), `--files-from`, and tree facts
//! such as bare repositories. Never follows symlinks; regular files only.

use std::path::{Path, PathBuf};

use crate::Error;

/// A file selected for loading.
#[derive(Debug, Clone)]
pub struct FileCandidate {
    /// Path relative to the scan root.
    pub path: PathBuf,
}

/// Walk `root` and return candidate files. Stub: checks the root, returns nothing.
pub fn walk(root: &Path) -> Result<Vec<FileCandidate>, Error> {
    let meta = std::fs::metadata(root).map_err(|source| Error::Io {
        path: root.to_path_buf(),
        source,
    })?;
    if !meta.is_dir() {
        return Err(Error::Usage(format!("{}: not a directory", root.display())));
    }
    Ok(Vec::new())
}
