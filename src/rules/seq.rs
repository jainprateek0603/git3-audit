//! Shared by the sequence rules (G33xx, G37xx): which repository of the unit
//! an event runs in, and which directory a remote names.

use crate::analyze::Cwd;

/// Latest repository whose directory holds `dir`: `(index, maybe)`. Known
/// matches win over maybe-matches.
pub(super) fn repo_of<R>(
    repos: &[R],
    dir_of: impl Fn(&R) -> &Cwd,
    dir: &Cwd,
) -> Option<(usize, bool)> {
    let latest = |want: Option<bool>| repos.iter().rposition(|r| dir.inside(dir_of(r)) == want);
    latest(Some(true))
        .map(|i| (i, false))
        .or_else(|| latest(None).map(|i| (i, true)))
}

/// `host:path` (not `C:\path`).
pub(super) fn scp_like(u: &str) -> bool {
    u.find(':').is_some_and(|c| c > 1 && !u[..c].contains('/'))
}

/// A static path, not a URL, a remote name or a variable.
pub(super) fn local_path(u: &str) -> bool {
    !u.contains("://")
        && !u.contains('$')
        && !u.contains('@')
        && !scp_like(u)
        && (u.contains('/') || u.starts_with('.') || u.ends_with(".git"))
}
