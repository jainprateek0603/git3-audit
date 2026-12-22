//! `cargo xtask docs-gen [--check]`: write `docs/rules/` from rule metadata,
//! or report pages that differ from it.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use git3_audit::rules::{RULES, doc};

pub fn run(args: &[String]) -> ExitCode {
    let check = match args {
        [] => false,
        [a] if a == "--check" => true,
        _ => {
            eprintln!("usage: cargo xtask docs-gen [--check]");
            return ExitCode::from(2);
        }
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is inside the repository");
    let changed = match sync(&root.join(doc::DOCS_DIR), &doc::pages(RULES), check) {
        Ok(changed) => changed,
        Err(e) => {
            eprintln!("xtask: {}: {e}", doc::DOCS_DIR);
            return ExitCode::FAILURE;
        }
    };
    let verb = if check { "stale" } else { "updated" };
    for name in &changed {
        println!("{verb}: {}/{name}", doc::DOCS_DIR);
    }
    if changed.is_empty() {
        println!("{}: up to date", doc::DOCS_DIR);
    } else if check {
        eprintln!("xtask: run `cargo xtask docs-gen` and commit the result");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Names of files that differ from `pages`, including Markdown files that no
/// longer belong there. Unless `check`, make the folder match.
fn sync(dir: &Path, pages: &[(String, String)], check: bool) -> io::Result<BTreeSet<String>> {
    let mut changed = BTreeSet::new();
    if !check {
        std::fs::create_dir_all(dir)?;
    }
    for (name, text) in pages {
        let path = dir.join(name);
        if std::fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            changed.insert(name.clone());
            if !check {
                std::fs::write(&path, text)?;
            }
        }
    }
    if dir.is_dir() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".md") && !pages.iter().any(|(n, _)| *n == name) {
                if !check {
                    std::fs::remove_file(entry.path())?;
                }
                changed.insert(name);
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_reports_then_repairs() {
        let dir = std::env::temp_dir().join(format!("xtask-docs-gen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("A.md"), "old").unwrap();
        std::fs::write(dir.join("GONE.md"), "x").unwrap();
        let pages = [
            ("A.md".to_string(), "new".to_string()),
            ("B.md".into(), "b".into()),
        ];
        let names = |s: BTreeSet<String>| s.into_iter().collect::<Vec<_>>();
        let all = ["A.md", "B.md", "GONE.md"];
        assert_eq!(names(sync(&dir, &pages, true).unwrap()), all);
        assert_eq!(std::fs::read_to_string(dir.join("A.md")).unwrap(), "old");
        assert_eq!(names(sync(&dir, &pages, false).unwrap()), all);
        assert!(sync(&dir, &pages, true).unwrap().is_empty());
        assert!(!dir.join("GONE.md").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
