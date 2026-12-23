//! G34xx: commands and features that Git 3.0 removes.

use super::settings::{alias_command, is_true, settings};
use super::{
    ALL_GIT, Confidence, DefaultState, Example, FactRule, FixTemplate, Out, Premise, PremiseStatus,
    RuleMeta, Severity, UnitCtx, change,
};
use crate::analyze::{AccessMode, GitCall};
use crate::version::GitVersion;

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    since(id, text, ALL_GIT)
}

const fn since(id: &'static str, text: &'static str, min_git: GitVersion) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git,
    }
}

/// Calls and aliases that run git subcommand `sub` with arguments accepted
/// by `args`.
fn removed_command(
    u: &UnitCtx<'_>,
    out: &mut Out<'_>,
    sub: &str,
    args: impl Fn(&[&str]) -> bool,
    message: &str,
) {
    for (region, facts) in u.facts.regions.iter().enumerate() {
        let matches = |g: &&GitCall| {
            let words: Vec<&str> = g
                .args
                .iter()
                .filter_map(|w| w.text.as_deref())
                .take_while(|a| *a != "--")
                .collect();
            g.sub_text() == Some(sub) && args(&words)
        };
        for g in facts.git_calls.iter().filter(matches) {
            let minus = u8::from(facts.commands[g.command].degraded)
                + u8::from(g.dynamic_exe)
                + u8::from(g.globals.unknown);
            out.hit(region, &g.span, message.to_string(), minus, None);
        }
    }
    for s in settings(u) {
        if s.key.starts_with("alias.") && !(s.from_file && s.value.starts_with('!')) {
            let words = alias_command(&s.value);
            if words.first() == Some(&sub) && args(&words[1..]) {
                out.hit_at(s.at, message.to_string(), s.minus, None);
            }
        }
    }
}

pub(super) static G3401: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3401",
        slug: "removed-whatchanged",
        title: "removed command",
        status: PremiseStatus::AlreadyBroken { since: "2.51" },
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::WHATCHANGED,
        explain: "`git whatchanged` already stops with an error unless `--i-still-use-this` is given. Git 3.0 removes the command, so calls with that flag, and aliases for the command, are reported too.",
        fixes: &[fix("log", "`git log --raw --no-merges <options>`")],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "git whatchanged --since=1.week\n"),
            Example::fires("a.sh", "sudo git -C repo whatchanged --i-still-use-this\n"),
            Example::fires("a.sh", "git-whatchanged -p\n"),
            Example::fires("a.py", "subprocess.run([\"git\", \"whatchanged\"])\n"),
            Example::fires(".gitconfig", "[alias]\n\twc = whatchanged -p\n"),
            Example::fires("a.sh", "git config --global alias.wc '!git whatchanged'\n"),
            Example::fires("a.ps1", "& git.exe whatchanged `\n  --since=1.week\n"),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    runs-on: windows-latest\n    steps:\n      - shell: powershell\n        run: |\n          $log = git whatchanged -p\n",
            ),
            Example::fires("Makefile", "log:\n\t@git whatchanged > $@\n"),
            Example::silent("a.sh", "git log --raw --no-merges\n"),
            Example::silent(
                "a.sh",
                "echo \"git whatchanged is gone\" # git whatchanged\n",
            ),
            Example::silent(".gitconfig", "[alias]\n\twhatchanged = log --raw\n"),
            Example::silent("a.py", "log.info('git whatchanged is gone')\n"),
            Example::silent(
                "a.ps1",
                "Write-Host \"git whatchanged is gone\" # git whatchanged\n",
            ),
            Example::silent("a.ps1", "$help = @'\ngit whatchanged\n'@\n"),
            Example::silent(
                "Makefile",
                "define HELP\ngit whatchanged is gone\nendef\nx: # git whatchanged\n\t@echo git whatchanged\n",
            ),
        ],
    },
    check: |u, out| {
        removed_command(
            u,
            out,
            "whatchanged",
            |_| true,
            "`git whatchanged` is removed in Git 3.0, and needs `--i-still-use-this` since 2.51",
        );
    },
};

pub(super) static G3402: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3402",
        slug: "removed-pack-redundant",
        title: "removed command",
        status: PremiseStatus::AlreadyBroken { since: "2.41" },
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::PACK_REDUNDANT,
        explain: "`git pack-redundant` already stops with an error unless `--i-still-use-this` is given. Git 3.0 removes the command.",
        fixes: &[fix(
            "repack",
            "drop the call; `git repack -a -d` or `git gc` consolidates packs",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "git pack-redundant --all | xargs rm\n"),
            Example::fires("a.sh", "git-pack-redundant --all\n"),
            Example::fires("a.js", "execFile('git', ['pack-redundant', '--all'])\n"),
            Example::fires(
                "a.ps1",
                "git pack-redundant --all | ForEach-Object { Remove-Item $_ }\n",
            ),
            Example::fires("Makefile", "gc: ; -$(GIT) pack-redundant --all\n"),
            Example::silent("a.sh", "git repack -a -d\n"),
            Example::silent("a.sh", "git gc # not pack-redundant\n"),
            Example::silent("a.sh", "echo git pack-redundant\n"),
            Example::silent("a.ps1", "git repack -a -d\n"),
            Example::silent("Makefile", "TOOLS = git pack-redundant\n"),
        ],
    },
    check: |u, out| {
        removed_command(
            u,
            out,
            "pack-redundant",
            |_| true,
            "`git pack-redundant` is removed in Git 3.0, and needs `--i-still-use-this` since 2.41",
        );
    },
};

pub(super) static G3403: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3403",
        slug: "removed-name-rev-stdin",
        title: "removed option",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::NAME_REV_STDIN,
        explain: "Git 3.0 removes `git name-rev --stdin`. Its replacement, `--annotate-stdin`, exists since Git 2.36, so no single spelling works on every version.",
        fixes: &[
            since(
                "annotate-stdin",
                "`git name-rev --annotate-stdin`",
                GitVersion::new(2, 36, 0),
            ),
            fix(
                "detect",
                "no spelling works on every version; detect it: `case $(git name-rev -h 2>&1) in *annotate-stdin*) opt=--annotate-stdin ;; *) opt=--stdin ;; esac`",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "git log | git name-rev --stdin\n"),
            Example::fires("a.sh", "git name-rev --name-only --stdin < revs\n"),
            Example::fires("a.py", "os.system('git log | git name-rev --stdin')\n"),
            Example::fires(
                "a.ps1",
                "git log | & 'C:\\Program Files\\Git\\bin\\git.exe' name-rev --stdin\n",
            ),
            Example::fires("Makefile", "x:\n\tgit log | \\\n\t  git name-rev --stdin\n"),
            Example::silent("a.sh", "git log | git name-rev --annotate-stdin\n"),
            Example::silent("a.sh", "git name-rev HEAD\n"),
            Example::silent("a.sh", "git update-ref --stdin\n"),
            Example::silent("a.ps1", "git log | git name-rev --annotate-stdin\n"),
        ],
    },
    check: |u, out| {
        removed_command(
            u,
            out,
            "name-rev",
            |a| a.contains(&"--stdin"),
            "`git name-rev --stdin` is removed in Git 3.0",
        );
    },
};

pub(super) static G3404: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3404",
        slug: "removed-grafts",
        title: "uses the grafts file",
        status: PremiseStatus::Announced,
        severity: Severity::Warning,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::GRAFTS,
        explain: "Git 3.0 is announced to drop grafts (`.git/info/grafts` and `GIT_GRAFT_FILE`), and history would then show the original parents again. The removal is not in Git's code yet, so the severity is `warning`.",
        fixes: &[
            since(
                "convert",
                "run `git replace --convert-graft-file` once",
                GitVersion::new(2, 18, 0),
            ),
            fix("graft", "`git replace --graft <commit> [<parent>...]`"),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "echo \"$c $p\" >> .git/info/grafts\n"),
            Example::fires("a.sh", "GIT_GRAFT_FILE=g git log\n"),
            Example::fires("a.sh", "export GIT_GRAFT_FILE=/tmp/g\n"),
            Example::fires("a.py", "open('.git/info/grafts', 'w')\n"),
            Example::fires(
                "a.ps1",
                "Add-Content .git/info/grafts \"$commit $parent\"\n",
            ),
            Example::fires("a.ps1", "$env:GIT_GRAFT_FILE = 'grafts'\n"),
            Example::silent("a.sh", "echo x >> .git/info/exclude\n"),
            Example::silent("a.sh", "git replace --graft HEAD\n"),
            Example::silent("a.sh", "echo $GIT_GRAFT_FILE\n"),
            Example::silent("a.ps1", "$file = $env:GIT_GRAFT_FILE\n"),
        ],
    },
    check: |u, out| {
        const MESSAGE: &str = "grafts files are deprecated and will stop working in Git 3.0";
        for (region, facts) in u.facts.regions.iter().enumerate() {
            for a in &facts.accesses {
                if a.path.git_rel.as_deref() == Some("info/grafts") {
                    out.hit(region, &a.span, MESSAGE.into(), u8::from(a.degraded), None);
                }
            }
            let mut calls = facts.git_calls.iter().peekable();
            for (i, c) in facts.commands.iter().enumerate() {
                let call = calls.next_if(|g| g.command == i);
                let exported = !c.declaration || c.argv.first().is_some_and(|w| w.is("export"));
                let env = call.map_or(&c.env, |g| &g.env);
                for (_, w) in env
                    .iter()
                    .filter(|(k, _)| exported && k == "GIT_GRAFT_FILE")
                {
                    out.hit(region, &w.span, MESSAGE.into(), u8::from(c.degraded), None);
                }
            }
        }
    },
};

pub(super) static G3405: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3405",
        slug: "removed-legacy-remote-dirs",
        title: "uses a legacy remote directory",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::REMOTE_DIRS,
        explain: "Git 3.0 no longer reads remotes from files in `.git/remotes/` and `.git/branches/`. Only remotes in the config count.\n\n\
                  Deleting these directories is harmless and is not reported. Only reading or testing them is a warning.",
        fixes: &[fix(
            "remote-add",
            "`git remote add <name> <url>`; migrate an existing file with `git remote rename <name> <name>`",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "echo \"URL: $u\" > .git/remotes/origin\n"),
            Example::fires("a.sh", "echo \"$u\" > \"$GIT_DIR/branches/up\"\n"),
            Example::fires("a.sh", "ls .git/branches\n"),
            Example::fires("a.ps1", "Get-ChildItem .git/branches\n"),
            Example::silent("a.sh", "cat .git/refs/remotes/origin/main\n"),
            Example::silent("a.sh", "git remote add origin \"$u\"\n"),
            Example::silent("a.sh", "rm -rf .git/branches .git/remotes\n"),
            Example::silent("a.ps1", "git remote add origin $url\n"),
        ],
    },
    check: |u, out| {
        for (region, facts) in u.facts.regions.iter().enumerate() {
            for a in &facts.accesses {
                let dir = a.path.git_rel.as_deref().and_then(|r| r.split('/').next());
                // cleaning them up is harmless
                if matches!(dir, Some("remotes" | "branches")) && a.mode != AccessMode::Delete {
                    let msg = format!("Git 3.0 no longer reads remotes from `{}`", a.path.raw);
                    let from = out.sink.hits.len();
                    out.hit(region, &a.span, msg, u8::from(a.degraded), None);
                    // looking there finds nothing new, but fails nothing either
                    let looks = matches!(
                        a.mode,
                        AccessMode::Read | AccessMode::List | AccessMode::Exists
                    );
                    if looks {
                        out.sink.hits[from].1.severity = Some(Severity::Warning);
                    }
                }
            }
        }
    },
};

pub(super) static G3406: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3406",
        slug: "removed-comment-char-auto",
        title: "removed setting",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::COMMENT_CHAR,
        explain: "Git 3.0 no longer accepts `auto` for `core.commentChar` and `core.commentString`. The setting is found in gitconfig files, `git config` calls, `-c` options and `GIT_CONFIG_KEY_n` variables.",
        fixes: &[fix(
            "fixed-char",
            "use one character (`git config core.commentChar ';'`) or unset the key",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires(".gitconfig", "[core]\n\tcommentChar = auto\n"),
            Example::fires("a.sh", "git config --global core.commentChar auto\n"),
            Example::fires("a.sh", "git -c core.commentString=AUTO commit\n"),
            Example::fires(
                "a.sh",
                "export GIT_CONFIG_KEY_0=core.commentchar\nexport GIT_CONFIG_VALUE_0=auto\n",
            ),
            Example::fires("a.ps1", "git config --global core.commentChar auto\n"),
            Example::fires("Makefile", "x:\n\t@git config core.commentChar auto\n"),
            Example::silent(".gitconfig", "[core]\n\tcommentChar = ;\n"),
            Example::silent("a.sh", "git config --unset core.commentChar auto\n"),
            Example::silent("a.sh", "git config gc.auto auto\n"),
            Example::silent("a.ps1", "git config core.commentChar ';'\n"),
        ],
    },
    check: |u, out| {
        for s in settings(u) {
            if matches!(s.key.as_str(), "core.commentchar" | "core.commentstring")
                && s.value.eq_ignore_ascii_case("auto")
            {
                let msg = "a comment character of `auto` is an error in Git 3.0".to_string();
                out.hit_at(s.at, msg, s.minus, None);
            }
        }
    },
};

pub(super) static G3407: FactRule = FactRule {
    meta: RuleMeta {
        code: "G3407",
        slug: "removed-prefer-symlink-refs",
        title: "removed setting",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::High,
        default: DefaultState::On,
        change: change::SYMLINK_REFS,
        explain: "Git 3.0 no longer writes symbolic refs as symlinks, so `core.preferSymlinkRefs=true` has no effect. Existing symlinks can still be read, but tools that expect new ones do not find them.",
        fixes: &[fix(
            "remove",
            "remove the setting; read symbolic refs with `git symbolic-ref`",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires(".gitconfig", "[core]\n\tpreferSymlinkRefs = true\n"),
            Example::fires(".gitconfig", "[core]\n\tpreferSymlinkRefs\n"),
            Example::fires("a.sh", "git config core.preferSymlinkRefs yes\n"),
            Example::fires("a.sh", "git -c core.prefersymlinkrefs=1 checkout x\n"),
            Example::fires("a.ps1", "git config core.preferSymlinkRefs $true\n"),
            Example::silent(".gitconfig", "[core]\n\tpreferSymlinkRefs = false\n"),
            Example::silent("a.sh", "git config core.preferSymlinkRefs\n"),
            Example::silent("a.sh", "git config core.symlinks true\n"),
            Example::silent("a.ps1", "git config core.preferSymlinkRefs false\n"),
        ],
    },
    check: |u, out| {
        for s in settings(u) {
            if s.key == "core.prefersymlinkrefs" && is_true(&s.value) {
                let msg =
                    "`core.preferSymlinkRefs` is ignored in Git 3.0: HEAD is never written as a symlink"
                        .to_string();
                out.hit_at(s.at, msg, s.minus, None);
            }
        }
    },
};
