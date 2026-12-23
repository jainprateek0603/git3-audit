//! Runner (arch §8.2): start the command with our stdio, wait, pass its status
//! on. We outlive signals, so that the temporary files are removed.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};

use super::env::EnvChange;
use super::fail;
use crate::{Error, Exit};

pub use imp::Signals;

pub fn run(
    program: &Path,
    args: &[OsString],
    env: &EnvChange,
    stdin: Stdio,
    signals: &Signals,
) -> Result<Exit, Error> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(stdin);
    env.apply(&mut cmd);
    let started = signals.start(|| cmd.spawn());
    let mut child = match started {
        None => return Ok(Exit::Command(signals.stopped().unwrap_or(125))),
        Some(Ok(child)) => child,
        // An existing script is "not found" when its interpreter is missing.
        Some(Err(e)) if e.kind() == ErrorKind::NotFound && !program.is_file() => {
            return Err(Error::Simulate {
                exit: Exit::NOT_FOUND,
                message: format!("command not found: {}", program.display()),
            });
        }
        Some(Err(e)) => return Err(cannot_execute(program, Some(&e))),
    };
    let status = child.wait();
    signals.ended();
    let status = status.map_err(|e| fail(format!("cannot wait for {}: {e}", program.display())))?;
    Ok(Exit::Command(code(status)))
}

/// Status 126.
pub fn cannot_execute(program: &Path, why: Option<&std::io::Error>) -> Error {
    let mut message = format!("cannot execute {}", program.display());
    if let Some(e) = why {
        message.push_str(&format!(": {e}"));
    }
    // 193: not a Win32 program.
    if cfg!(windows) && why.is_none_or(|e| e.raw_os_error() == Some(193)) {
        message.push_str(
            "; Windows does not start such a file by itself, so name its interpreter, e.g. `-- bash <file>` or `-- pwsh -File <file>`",
        );
    }
    Error::Simulate {
        exit: Exit::CANNOT_EXECUTE,
        message,
    }
}

/// A command ended by a signal has the status 128 + number, as in a shell.
fn code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(125)
}

#[cfg(unix)]
mod imp {
    use std::sync::{Arc, Mutex, PoisonError};

    use rustix::process::{Pid, Signal, kill_process};
    use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};

    use super::*;

    #[derive(Default)]
    struct State {
        child: Option<Pid>,
        stopped: Option<i32>,
    }

    /// Ctrl-C reaches the command through the terminal. SIGTERM and SIGHUP
    /// can be sent to us alone, so they are passed on.
    pub struct Signals(Arc<Mutex<State>>);

    impl Signals {
        pub fn install() -> Result<Signals, Error> {
            let ignored = ignored();
            let handled = [SIGINT, SIGQUIT, SIGTERM, SIGHUP]
                .into_iter()
                // A handler would undo `nohup` for the command.
                .filter(|s| ignored & (1 << (s - 1)) == 0);
            let mut signals = signal_hook::iterator::Signals::new(handled)
                .map_err(|e| fail(format!("cannot handle signals: {e}")))?;
            let state = Arc::new(Mutex::new(State::default()));
            let shared = Arc::clone(&state);
            std::thread::spawn(move || {
                for signal in signals.forever() {
                    let mut s = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    s.stopped.get_or_insert(128 + signal);
                    let pass = match signal {
                        SIGTERM => Signal::TERM,
                        SIGHUP => Signal::HUP,
                        _ => continue,
                    };
                    if let Some(pid) = s.child {
                        let _ = kill_process(pid, pass);
                    }
                }
            });
            Ok(Signals(state))
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, State> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// The status for a signal that arrived, if one did.
        pub fn stopped(&self) -> Option<i32> {
            self.lock().stopped
        }

        /// Start the command unless a signal has already asked us to stop.
        pub(super) fn start(
            &self,
            spawn: impl FnOnce() -> std::io::Result<Child>,
        ) -> Option<std::io::Result<Child>> {
            let mut s = self.lock();
            if s.stopped.is_some() {
                return None;
            }
            let child = spawn();
            s.child = child.as_ref().ok().map(Pid::from_child);
            Some(child)
        }

        pub(super) fn ended(&self) {
            self.lock().child = None;
        }
    }

    /// Bit mask of the signals this process was told to ignore (Linux only).
    fn ignored() -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                let mask = s.lines().find_map(|l| l.strip_prefix("SigIgn:"))?;
                u64::from_str_radix(mask.trim(), 16).ok()
            })
            .unwrap_or(0)
    }
}

#[cfg(not(unix))]
mod imp {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// Ctrl-C reaches every program of the console, so the command gets it too.
    pub struct Signals(Arc<AtomicBool>);

    impl Signals {
        pub fn install() -> Result<Signals, Error> {
            let stopped = Arc::new(AtomicBool::new(false));
            #[cfg(windows)]
            {
                let flag = Arc::clone(&stopped);
                ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))
                    .map_err(|e| fail(format!("cannot handle Ctrl-C: {e}")))?;
            }
            Ok(Signals(stopped))
        }

        /// The status for Ctrl-C, if it was pressed.
        pub fn stopped(&self) -> Option<i32> {
            self.0.load(Ordering::SeqCst).then_some(130)
        }

        pub(super) fn start(
            &self,
            spawn: impl FnOnce() -> std::io::Result<Child>,
        ) -> Option<std::io::Result<Child>> {
            self.stopped().is_none().then(spawn)
        }

        pub(super) fn ended(&self) {}
    }
}
