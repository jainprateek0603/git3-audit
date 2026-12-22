//! Classification: `FileKind` from path rules and shebang (arch §6.2).
//!
//! First match wins. Inputs are the repo-relative path with `/` separators
//! and the first bytes of the file (for the shebang and `action.yml`'s
//! `runs:` key). Returns `None` for files the scanner ignores.

/// CI systems with their own YAML file, not GitHub or GitLab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CiProvider {
    CircleCi,
    Azure,
    Bitbucket,
    Travis,
    Drone,
    Woodpecker,
    Buildkite,
}

/// Languages scanned for string literals and list-form argv.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CodeLang {
    Python,
    JavaScript,
    Go,
    Ruby,
    Rust,
    Jvm,
    Groovy,
    CSharp,
    Php,
    Perl,
    Sql,
    Prisma,
    C,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileKind {
    GhaWorkflow,
    GhaAction,
    GitlabCi,
    CiYaml(CiProvider),
    GenericYaml,
    Dockerfile,
    Makefile,
    /// `zsh`: parsed as bash, confidence −1.
    Shell {
        zsh: bool,
    },
    Pwsh,
    Cmd,
    GitConfig,
    Code(CodeLang),
    /// Skipped unless `--include-docs`.
    Docs,
}

impl FileKind {
    pub fn name(self) -> &'static str {
        match self {
            FileKind::GhaWorkflow => "github-workflow",
            FileKind::GhaAction => "github-action",
            FileKind::GitlabCi => "gitlab-ci",
            FileKind::CiYaml(_) => "ci-yaml",
            FileKind::GenericYaml => "yaml",
            FileKind::Dockerfile => "dockerfile",
            FileKind::Makefile => "makefile",
            FileKind::Shell { .. } => "shell",
            FileKind::Pwsh => "powershell",
            FileKind::Cmd => "cmd",
            FileKind::GitConfig => "gitconfig",
            FileKind::Code(_) => "code",
            FileKind::Docs => "docs",
        }
    }
}

/// Classify a file. `path` is repo-relative with `/` separators; `head` is
/// the start of the file (a few hundred bytes are enough).
pub fn classify(path: &str, head: &[u8]) -> Option<FileKind> {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let dir = lower.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let yaml = ext == "yml" || ext == "yaml";

    // --- YAML-based CI
    if yaml {
        if dir == ".github/workflows" || dir.ends_with("/.github/workflows") {
            return Some(FileKind::GhaWorkflow);
        }
        if (name == "action.yml" || name == "action.yaml") && has_runs_key(head) {
            return Some(FileKind::GhaAction);
        }
        if name == ".gitlab-ci.yml" || name.ends_with(".gitlab-ci.yml") {
            return Some(FileKind::GitlabCi);
        }
        if let Some(p) = ci_provider(&lower, name, dir) {
            return Some(FileKind::CiYaml(p));
        }
        return Some(FileKind::GenericYaml);
    }

    // --- containers and make. `Dockerfile.dev` is a Dockerfile, but
    // `dockerfile.rs` and `containerfile_test.go` are source code.
    let source_code = code_lang(ext).is_some() || script_kind(ext).is_some();
    if name == "dockerfile"
        || name.ends_with(".dockerfile")
        || (!source_code && (name.starts_with("dockerfile.") || name.starts_with("containerfile")))
    {
        return Some(FileKind::Dockerfile);
    }
    if matches!(name, "makefile" | "gnumakefile") || ext == "mk" {
        return Some(FileKind::Makefile);
    }

    // --- git config (before shell: `.config/git/config` has no extension)
    if matches!(name, ".gitconfig" | "gitconfig")
        || name.ends_with(".gitconfig")
        || lower == ".config/git/config"
        || lower.ends_with("/.config/git/config")
    {
        return Some(FileKind::GitConfig);
    }

    // --- shell by extension or well-known name
    if let Some(kind) = script_kind(ext) {
        return Some(kind);
    }
    if name == ".envrc" {
        return Some(FileKind::Shell { zsh: false });
    }

    // --- shebang wins over hook-dir guesses and code extensions
    if let Some(kind) = shebang_kind(head) {
        return Some(kind);
    }
    // Hook directories: husky hooks have no shebang. Only extensionless names.
    if ext.is_empty() && in_hook_dir(dir) {
        return Some(FileKind::Shell { zsh: false });
    }

    // --- code
    if name == "jenkinsfile" || name.starts_with("jenkinsfile.") {
        return Some(FileKind::Code(CodeLang::Groovy));
    }
    if matches!(ext, "md" | "markdown" | "rst" | "adoc" | "txt") {
        return Some(FileKind::Docs);
    }
    code_lang(ext).map(FileKind::Code)
}

/// Shell-like scripts by (lower-case) extension.
fn script_kind(ext: &str) -> Option<FileKind> {
    Some(match ext {
        "sh" | "bash" | "ksh" | "bats" => FileKind::Shell { zsh: false },
        "zsh" => FileKind::Shell { zsh: true },
        "ps1" | "psm1" => FileKind::Pwsh,
        "cmd" | "bat" => FileKind::Cmd,
        _ => return None,
    })
}

/// Source languages by (lower-case) extension.
fn code_lang(ext: &str) -> Option<CodeLang> {
    Some(match ext {
        "py" => CodeLang::Python,
        "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => CodeLang::JavaScript,
        "go" => CodeLang::Go,
        "rb" => CodeLang::Ruby,
        "rs" => CodeLang::Rust,
        "java" | "kt" | "kts" | "scala" => CodeLang::Jvm,
        "groovy" | "gradle" => CodeLang::Groovy,
        "cs" => CodeLang::CSharp,
        "php" => CodeLang::Php,
        "pl" | "pm" => CodeLang::Perl,
        "sql" => CodeLang::Sql,
        "prisma" => CodeLang::Prisma,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" => CodeLang::C,
        _ => return None,
    })
}

fn ci_provider(lower: &str, name: &str, dir: &str) -> Option<CiProvider> {
    let in_dir = |d: &str| dir == d || dir.ends_with(&format!("/{d}"));
    if in_dir(".circleci") && (name == "config.yml" || name == "config.yaml") {
        return Some(CiProvider::CircleCi);
    }
    if name.starts_with("azure-pipelines") {
        return Some(CiProvider::Azure);
    }
    if name == "bitbucket-pipelines.yml" {
        return Some(CiProvider::Bitbucket);
    }
    if name == ".travis.yml" {
        return Some(CiProvider::Travis);
    }
    if name == ".drone.yml" {
        return Some(CiProvider::Drone);
    }
    if name.starts_with(".woodpecker") || lower.contains(".woodpecker/") {
        return Some(CiProvider::Woodpecker);
    }
    if in_dir(".buildkite") {
        return Some(CiProvider::Buildkite);
    }
    None
}

fn in_hook_dir(dir: &str) -> bool {
    let last = dir.rsplit('/').next().unwrap_or(dir);
    matches!(last, ".githooks" | "hooks" | "git-hooks")
        || dir == ".husky"
        || dir.ends_with("/.husky")
}

/// `runs:` at the start of a line: a GitHub action definition.
fn has_runs_key(head: &[u8]) -> bool {
    head.split(|&b| b == b'\n' || b == b'\r')
        .any(|l| l.starts_with(b"runs:"))
}

/// Shell interpreters we parse, from `#!`. Looks past line 1 for the
/// Tcl `exec wish|tclsh` trick (`#!/bin/sh` + `exec wish "$0"`), spike 1.
fn shebang_kind(head: &[u8]) -> Option<FileKind> {
    let first = head.split(|&b| b == b'\n').next()?;
    let line = std::str::from_utf8(first.strip_prefix(b"#!")?).ok()?.trim();
    let mut words = line.split_whitespace();
    let prog = words.next()?;
    let mut base = prog.rsplit('/').next().unwrap_or(prog);
    if base == "env" {
        // `#!/usr/bin/env -S bash -e` → skip env options
        base = words.find(|w| !w.starts_with('-'))?;
    }
    let base = base.trim_end_matches(".exe");
    let kind = match base {
        "sh" | "bash" | "dash" | "ksh" | "mksh" | "ash" | "busybox" => {
            FileKind::Shell { zsh: false }
        }
        "zsh" => FileKind::Shell { zsh: true },
        "pwsh" | "powershell" => FileKind::Pwsh,
        "python" | "python3" | "python2" => FileKind::Code(CodeLang::Python),
        "node" | "deno" | "bun" => FileKind::Code(CodeLang::JavaScript),
        "ruby" => FileKind::Code(CodeLang::Ruby),
        "perl" => FileKind::Code(CodeLang::Perl),
        _ => return None,
    };
    if matches!(kind, FileKind::Shell { .. }) && is_tcl_exec_trick(head) {
        return None;
    }
    Some(kind)
}

fn is_tcl_exec_trick(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&head[..head.len().min(1024)]);
    text.lines().take(8).any(|l| {
        let l = l.trim_start();
        l.starts_with("exec wish") || l.starts_with("exec tclsh")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use CiProvider as P;
    use FileKind as K;

    fn k(path: &str) -> Option<FileKind> {
        classify(path, b"")
    }

    #[test]
    fn yaml_ci_files() {
        let sh = Some(K::GhaWorkflow);
        assert_eq!(k(".github/workflows/ci.yml"), sh);
        assert_eq!(k("sub/.github/workflows/x.YAML"), sh);
        assert_eq!(
            classify("action.yml", b"name: x\nruns:\n  using: composite\n"),
            Some(K::GhaAction)
        );
        assert_eq!(classify("action.yml", b"name: x\n"), Some(K::GenericYaml));
        assert_eq!(k(".gitlab-ci.yml"), Some(K::GitlabCi));
        assert_eq!(k("ci/build.gitlab-ci.yml"), Some(K::GitlabCi));
        assert_eq!(k(".circleci/config.yml"), Some(K::CiYaml(P::CircleCi)));
        assert_eq!(k("azure-pipelines.release.yml"), Some(K::CiYaml(P::Azure)));
        assert_eq!(k("bitbucket-pipelines.yml"), Some(K::CiYaml(P::Bitbucket)));
        assert_eq!(k(".travis.yml"), Some(K::CiYaml(P::Travis)));
        assert_eq!(k(".drone.yml"), Some(K::CiYaml(P::Drone)));
        assert_eq!(k(".woodpecker/test.yml"), Some(K::CiYaml(P::Woodpecker)));
        assert_eq!(k(".buildkite/pipeline.yml"), Some(K::CiYaml(P::Buildkite)));
        assert_eq!(k("docker-compose.yml"), Some(K::GenericYaml));
    }

    #[test]
    fn docker_make_gitconfig() {
        for p in [
            "Dockerfile",
            "Dockerfile.dev",
            "app.Dockerfile",
            "x.dockerfile",
            "Containerfile",
            "Containerfile.dev",
            "dockerfile.alpine",
            "Dockerfile.node18",
            "docker/Dockerfile.ubuntu-22.04",
        ] {
            assert_eq!(k(p), Some(K::Dockerfile), "{p}");
        }
        for (p, kind) in [
            ("src/extract/dockerfile.rs", K::Code(CodeLang::Rust)),
            ("dockerfile.py", K::Code(CodeLang::Python)),
            ("lib/Dockerfile.ts", K::Code(CodeLang::JavaScript)),
            ("containerfile_test.go", K::Code(CodeLang::Go)),
            ("dockerfile.sh", K::Shell { zsh: false }),
            ("dockerfile.yml", K::GenericYaml),
        ] {
            assert_eq!(k(p), Some(kind), "{p}");
        }
        for p in ["Makefile", "makefile", "GNUmakefile", "rules.mk"] {
            assert_eq!(k(p), Some(K::Makefile), "{p}");
        }
        for p in [
            ".gitconfig",
            "gitconfig",
            "team.gitconfig",
            ".config/git/config",
            "home/.config/git/config",
        ] {
            assert_eq!(k(p), Some(K::GitConfig), "{p}");
        }
        assert_eq!(
            k(".git/config"),
            None,
            "repo internals are pruned by discover, not scanned"
        );
    }

    #[test]
    fn shell_by_extension_name_hook_dir_and_shebang() {
        for p in ["a.sh", "b.bash", "c.ksh", "t.bats", ".envrc"] {
            assert_eq!(k(p), Some(K::Shell { zsh: false }), "{p}");
        }
        assert_eq!(k("x.zsh"), Some(K::Shell { zsh: true }));
        assert_eq!(
            k(".husky/pre-commit"),
            Some(K::Shell { zsh: false }),
            "husky: no shebang"
        );
        assert_eq!(k(".githooks/pre-push"), Some(K::Shell { zsh: false }));
        assert_eq!(k("tools/hooks/commit-msg"), Some(K::Shell { zsh: false }));
        assert_eq!(k("tools/hooks/README.md"), Some(K::Docs));
        assert_eq!(
            classify("bin/deploy", b"#!/bin/sh\nset -e\n"),
            Some(K::Shell { zsh: false })
        );
        assert_eq!(
            classify("bin/x", b"#!/usr/bin/env bash\n"),
            Some(K::Shell { zsh: false })
        );
        assert_eq!(
            classify("bin/x", b"#!/usr/bin/env -S bash -e\n"),
            Some(K::Shell { zsh: false })
        );
        assert_eq!(
            classify("bin/x", b"#! /bin/zsh\n"),
            Some(K::Shell { zsh: true })
        );
        assert_eq!(
            classify("bin/x", b"#!/usr/bin/env python3\n"),
            Some(K::Code(CodeLang::Python))
        );
        assert_eq!(classify("bin/x", b"no shebang\n"), None);
        assert_eq!(k("run.ps1"), Some(K::Pwsh));
        assert_eq!(k("build.CMD"), Some(K::Cmd));
    }

    #[test]
    fn tcl_exec_trick_is_not_shell() {
        let tcl =
            b"#!/bin/sh\n# the next line restarts using wish \\\nexec wish \"$0\" -- \"$@\"\n";
        assert_eq!(classify("gitk", tcl), None);
        assert_eq!(
            classify("gitk.sh", tcl),
            Some(K::Shell { zsh: false }),
            "extension wins"
        );
    }

    #[test]
    fn code_and_docs() {
        assert_eq!(k("x.py"), Some(K::Code(CodeLang::Python)));
        assert_eq!(k("web/app.tsx"), Some(K::Code(CodeLang::JavaScript)));
        assert_eq!(k("Jenkinsfile"), Some(K::Code(CodeLang::Groovy)));
        assert_eq!(k("schema.prisma"), Some(K::Code(CodeLang::Prisma)));
        assert_eq!(k("README.md"), Some(K::Docs));
        assert_eq!(k("logo.png"), None);
        assert_eq!(k("LICENSE"), None);
    }
}
