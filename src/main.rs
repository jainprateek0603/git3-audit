//! `git3-audit` binary: parse the command line, run, map the result to an exit code.

use clap::Parser;
use git3_audit::{Error, Exit, cli::Cli};

fn main() {
    let exit = real_main().unwrap_or_else(|err| {
        // The text can quote the scanned repository, e.g. its config.
        let text = git3_audit::report::text::log(&format!("{err:#}"));
        eprintln!("git3-audit: error: {text}");
        err.downcast_ref::<Error>()
            .map_or(Exit::Internal, Error::exit)
    });
    // Not `ExitCode`: on Windows the status of a simulated command has 32 bits.
    std::process::exit(exit.code())
}

fn real_main() -> anyhow::Result<Exit> {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // Status 2 could be the command's own.
        Err(e) if e.use_stderr() && std::env::args_os().nth(1).is_some_and(|a| a == "simulate") => {
            e.print()?;
            return Ok(Exit::SIMULATE);
        }
        Err(e) => e.exit(),
    };
    Ok(git3_audit::run(cli)?)
}
