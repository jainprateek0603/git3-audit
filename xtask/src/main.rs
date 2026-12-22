//! Maintainer tasks: `cargo xtask <task>`.

use std::process::ExitCode;

mod docs_gen;
mod premise;

const TASKS: &[(&str, &str)] = &[
    (
        "docs-gen",
        "write docs/rules from rule metadata (--check: only compare)",
    ),
    ("premise", "run premise and fix scripts against real Git"),
    (
        "drift",
        "check upstream BreakingChanges.adoc and git-next for drift",
    ),
    ("corpus", "scan the pinned corpus of public repositories"),
    ("schema-export", "export the JSON report schema"),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            usage();
            ExitCode::SUCCESS
        }
        Some("docs-gen") => docs_gen::run(&args[1..]),
        Some("premise") => premise::run(&args[1..]),
        Some(t) if TASKS.iter().any(|(name, _)| *name == t) => {
            eprintln!("xtask: `{t}` is not implemented yet");
            ExitCode::from(2)
        }
        Some(t) => {
            eprintln!("xtask: unknown task `{t}`");
            usage();
            ExitCode::from(2)
        }
    }
}

fn usage() {
    eprintln!("usage: cargo xtask <task>\n\ntasks:");
    for (name, about) in TASKS {
        eprintln!("  {name:<14} {about}");
    }
}
