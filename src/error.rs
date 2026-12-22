//! Library error type and process exit statuses (arch §5.1, §7).

use std::path::PathBuf;
use std::process::ExitCode;

/// Process exit status of `scan` (arch §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// Nothing at or above `--fail-on`.
    Clean = 0,
    /// Findings at or above `--fail-on`.
    Findings = 1,
    /// Usage, config or strict-mode I/O error.
    Usage = 2,
    /// Internal error.
    Internal = 3,
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        ExitCode::from(exit as u8)
    }
}

/// Errors that abort a run. Per-file problems are diagnostics, not errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The command line or config is invalid.
    #[error("{0}")]
    Usage(String),
    /// An I/O error on a path the user named.
    #[error("cannot read {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A report could not be written.
    #[error("cannot write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A bug in git3-audit.
    #[error("internal error: {0}")]
    Internal(String),
}

impl Error {
    /// Exit status for this error.
    pub fn exit(&self) -> Exit {
        match self {
            Error::Usage(_) | Error::Io { .. } | Error::Write { .. } => Exit::Usage,
            Error::Internal(_) => Exit::Internal,
        }
    }
}
