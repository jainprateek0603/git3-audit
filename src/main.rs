//! `git3-audit` binary: parse the command line, run, map the result to an exit code.

use std::process::ExitCode;

use clap::Parser;
use git3_audit::{Error, Exit, cli::Cli};

fn main() -> ExitCode {
    match real_main() {
        Ok(exit) => exit.into(),
        Err(err) => {
            eprintln!("git3-audit: error: {err:#}");
            let exit = err
                .downcast_ref::<Error>()
                .map_or(Exit::Internal, Error::exit);
            exit.into()
        }
    }
}

fn real_main() -> anyhow::Result<Exit> {
    let cli = Cli::parse();
    Ok(git3_audit::run(cli)?)
}
