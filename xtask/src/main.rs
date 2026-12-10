//! Maintainer tasks: `cargo xtask <task>`.

use std::process::ExitCode;

const TASKS: &[(&str, &str)] = &[
    ("docs-gen", "generate rule docs from rule metadata"),
    ("premise", "run premise and fix scripts against real Git"),
    (
        "drift",
        "check upstream BreakingChanges.adoc and git-next for drift",
    ),
    ("corpus", "scan the pinned corpus of public repositories"),
    ("schema-export", "export the JSON report schema"),
];

fn main() -> ExitCode {
    let task = std::env::args().nth(1);
    match task.as_deref() {
        None | Some("-h" | "--help" | "help") => {
            usage();
            ExitCode::SUCCESS
        }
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
