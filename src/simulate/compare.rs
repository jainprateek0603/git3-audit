//! `--compare` (arch §8.2): the command as it is today, then with the defaults
//! of Git 3.0, and what the two results say.

use std::ffi::OsString;
use std::io::{IsTerminal as _, stdin};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use super::env::EnvChange;
use super::run::{self, Signals};
use super::{Ready, probe, resolve_command, say, shown};
use crate::{Error, Exit};

/// Exit statuses of `--compare`: not those of the command.
const SAME: Exit = Exit::Command(0);
const BROKEN: Exit = Exit::Command(1);
const ALREADY_BROKEN: Exit = Exit::Command(2);
const REPAIRED: Exit = Exit::Command(3);

/// The status of a program ended by Ctrl-C.
const CTRL_C: i32 = 130;
/// `STATUS_CONTROL_C_EXIT`.
const CTRL_C_WINDOWS: i32 = 0xC000_013A_u32.cast_signed();

pub fn run(
    cmd: &[OsString],
    ready: &Ready,
    scratch: &Path,
    signals: &Signals,
) -> Result<Exit, Error> {
    let today = EnvChange::default();
    let no_difference = before(ready, scratch)?;
    let first = resolve_command(&cmd[0], &today)?;
    let second = if ready.change.sets().any(|(name, _)| name == "PATH") {
        resolve_command(&cmd[0], &ready.change)?
    } else {
        first.clone()
    };

    let mut statuses = [0; 2];
    let runs = [
        (first, &today, "today's defaults"),
        (second, &ready.change, ready.what.as_str()),
    ];
    for (i, (program, env, what)) in runs.into_iter().enumerate() {
        say(
            "simulate: ",
            &format!("run {} of 2, {what}: {}", i + 1, shown(cmd)),
        );
        // The first run would leave nothing of a pipe for the second.
        let input = if stdin().is_terminal() {
            Stdio::inherit()
        } else {
            Stdio::null()
        };
        let status = run::run(&program, &cmd[1..], env, input, signals)?.code();
        if let Some(status) = interrupted(status, signals) {
            say("simulate: ", "stopped, so there is no result");
            return Ok(Exit::Command(status));
        }
        statuses[i] = status;
    }
    let (exit, text) = verdict(statuses[0], statuses[1], ready, no_difference);
    say("simulate: result: ", &text);
    Ok(exit)
}

/// Say what the two runs are. Returns whether they have the same defaults.
fn before(ready: &Ready, scratch: &Path) -> Result<bool, Error> {
    say(
        "warning: ",
        "simulate: --compare runs the command twice. The second run finds what the first one left behind, so the command must clean up or not depend on it",
    );
    let Some(git) = probe::Git::on_path()? else {
        say(
            "warning: ",
            "simulate: there is no git on PATH for the first run",
        );
        return Ok(false);
    };
    let today = git.settings(&EnvChange::default(), scratch, "today")?;
    say(
        "simulate: ",
        &format!(
            "today: {} has {}; run 2 has {}",
            git.describe(),
            today.describe(),
            ready.seen.describe()
        ),
    );
    let same = today == ready.seen
        && (!ready.removals || git.lacks_removed_commands(&EnvChange::default())?);
    if same {
        say(
            "warning: ",
            "simulate: both runs have the same defaults, so this comparison says nothing about Git 3.0. Either your settings hide the new defaults or the Git on PATH already has them",
        );
    }
    Ok(same)
}

/// The status to stop with, when the user ended the run.
fn interrupted(status: i32, signals: &Signals) -> Option<i32> {
    if status == CTRL_C || (cfg!(windows) && status == CTRL_C_WINDOWS) {
        return Some(CTRL_C);
    }
    if status != 0 {
        // Another thread notes the signal, maybe a little after the command
        // has ended because of the same one.
        std::thread::sleep(Duration::from_millis(50));
    }
    signals.stopped()
}

fn verdict(today: i32, new: i32, ready: &Ready, no_difference: bool) -> (Exit, String) {
    let what = &ready.what;
    match (today, new) {
        (0, 0) => (SAME, format!("passes today, passes {what}")),
        (0, _) => {
            let mut text = format!("PASSES TODAY, FAILS {what} (status {new})");
            if no_difference {
                text.push_str(
                    ". Both runs had the same defaults, so the cause is something else: a file the first run left behind, or a command that does not always give the same result",
                );
                return (BROKEN, text);
            }
            text.push_str(
                "\n  If the command does not clean up after itself, first check that it also passes twice in a row today",
            );
            if ready.injected {
                text.push_str("\n  To find the default that breaks it, repeat with --only and one of the names above");
            }
            if !ready.approximate.is_empty() {
                text.push_str(&format!(
                    "\n  {} approximate here: a script that sets its own value with `git -c` or in a config file fails too, although it works with Git 3.0",
                    match ready.approximate.as_slice() {
                        [one] => format!("{one} is"),
                        all => format!("{} are", all.join(" and ")),
                    }
                ));
            }
            (BROKEN, text)
        }
        (_, 0) => (
            REPAIRED,
            format!(
                "fails today (status {today}), passes {what}. The failure today is not caused by Git 3.0; the command may need one of the new defaults, or something the first run left behind"
            ),
        ),
        _ => (
            ALREADY_BROKEN,
            format!(
                "fails today (status {today}), fails {what} (status {new}). It already fails without Git 3.0, so this does not show whether Git 3.0 breaks anything. Make it pass today, then compare again"
            ),
        ),
    }
}
