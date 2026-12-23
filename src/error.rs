//! Library error type and process exit statuses (arch §5.1, §7).

use std::path::PathBuf;

/// Process exit status (arch §7, and §8.2 for `simulate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Nothing at or above `--fail-on`.
    Clean,
    /// Findings at or above `--fail-on`.
    Findings,
    /// Usage, config or strict-mode I/O error.
    Usage,
    /// Internal error.
    Internal,
    /// `simulate`: the status of the command, or one of [`Exit::SIMULATE`],
    /// [`Exit::CANNOT_EXECUTE`] and [`Exit::NOT_FOUND`].
    Command(i32),
}

impl Exit {
    /// `simulate` itself failed (the convention of `env` and `timeout`).
    pub const SIMULATE: Exit = Exit::Command(125);
    /// The command exists but cannot be run.
    pub const CANNOT_EXECUTE: Exit = Exit::Command(126);
    /// There is no such command.
    pub const NOT_FOUND: Exit = Exit::Command(127);

    /// The number the operating system gets.
    pub fn code(self) -> i32 {
        match self {
            Exit::Clean => 0,
            Exit::Findings => 1,
            Exit::Usage => 2,
            Exit::Internal => 3,
            Exit::Command(code) => code,
        }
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
    /// `simulate` did not run the command.
    #[error("simulate: {message}")]
    Simulate { exit: Exit, message: String },
    /// A bug in git3-audit.
    #[error("internal error: {0}")]
    Internal(String),
}

impl Error {
    /// Exit status for this error.
    pub fn exit(&self) -> Exit {
        match self {
            Error::Usage(_) | Error::Io { .. } | Error::Write { .. } => Exit::Usage,
            Error::Simulate { exit, .. } => *exit,
            Error::Internal(_) => Exit::Internal,
        }
    }
}
