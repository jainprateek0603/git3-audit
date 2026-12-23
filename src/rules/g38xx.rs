//! G38xx: advisories about tools around Git. Data-driven: each names the
//! versions it was checked against. Off by default.

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FileCtx, FixTemplate, Hit, Premise,
    PremiseStatus, Rule, RuleMeta, Severity, Sink, change,
};
use crate::classify::FileKind;
use crate::extract::{YamlValue, yaml_values};

const ACTION: &str = "actions/checkout@";

/// Versions of `actions/checkout` that name the object format for SHA-1
/// repositories. None as of v7.0.1 (verified on 2026-12-08).
const KNOWN_FIXED: &[&str] = &[];

pub(super) struct CheckoutRule {
    meta: RuleMeta,
}

impl Rule for CheckoutRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn anchors(&self) -> &'static [&'static str] {
        &[ACTION]
    }

    /// One finding per file, at the first use: they all have one fix.
    fn check_file(&self, file: &FileCtx<'_>, sink: &mut Sink) {
        let text = &file.source.text;
        if !matches!(file.kind, FileKind::GhaWorkflow | FileKind::GhaAction)
            || !text.to_ascii_lowercase().contains(ACTION)
        {
            return;
        }
        let values = yaml_values(text);
        let uses: Vec<&YamlValue> = values
            .iter()
            .filter(|v| {
                v.path.last().is_some_and(|k| k == "uses")
                    && version(&v.value).is_some_and(|r| !KNOWN_FIXED.contains(&r))
                    && !pinned(&values, v)
            })
            .collect();
        let Some(first) = uses.first() else { return };
        let more = match uses.len() - 1 {
            0 => String::new(),
            1 => " (1 more use in this file)".into(),
            n => format!(" ({n} more uses in this file)"),
        };
        // without quotes
        let start = text[first.span.clone()]
            .find(first.value.as_str())
            .map_or(first.span.start, |i| first.span.start + i);
        let end = (start + first.value.len()).min(first.span.end);
        sink.push(Hit {
            code: self.meta.code,
            at: At::File(start..end),
            message: format!(
                "`{}` runs `git init` without an object format; with Git 3.0 on the runner that makes a SHA-256 repository, and the fetch from a SHA-1 one fails{more}",
                first.value
            ),
            minus: 0,
            fix: None,
            related: Vec::new(),
            severity: None,
        });
    }
}

fn version(uses: &str) -> Option<&str> {
    let head = uses.get(..ACTION.len())?;
    head.eq_ignore_ascii_case(ACTION)
        .then(|| &uses[ACTION.len()..])
}

/// The format is set before this step: by the environment of the workflow,
/// the job or the step, or by an earlier step of the job.
fn pinned(values: &[YamlValue], uses: &YamlValue) -> bool {
    // [jobs, build, steps, [1], uses] or [runs, steps, [1], uses]
    let p = &uses.path;
    let Some(n) = p.len().checked_sub(3) else {
        return false;
    };
    let (steps, step) = (&p[..n + 1], &p[..n + 2]);
    let index = |s: &str| s.trim_matches(['[', ']']).parse::<usize>().ok();
    values.iter().any(|v| {
        let Some((key, parent)) = v.path.split_last() else {
            return false;
        };
        let value = v.value.to_ascii_lowercase();
        if parent.last().is_some_and(|k| k == "env") {
            let of = &parent[..parent.len() - 1];
            return (of.is_empty() || of == &p[..n] || of == step)
                && ((key == "GIT_DEFAULT_HASH" && value == "sha1")
                    || value == "init.defaultobjectformat");
        }
        key == "run"
            && v.path.len() == p.len()
            && v.path.starts_with(steps)
            && index(&v.path[n + 1]) < index(&p[n + 1])
            && value.contains("sha1")
            && (value.contains("init.defaultobjectformat") || value.contains("git_default_hash"))
    })
}

pub(super) static G3801: CheckoutRule = CheckoutRule {
    meta: RuleMeta {
        code: "G3801",
        slug: "actions-checkout-default-hash",
        title: "`actions/checkout` depends on the default object format",
        status: PremiseStatus::Enforced,
        severity: Severity::Note,
        confidence: Confidence::Medium,
        default: DefaultState::Off,
        change: change::SHA256,
        explain: "`actions/checkout` runs `git init` and then fetches. It names the object format only for SHA-256 repositories (checked in v7.0.1 on 2026-12-08). When the runner has Git 3.0, a SHA-1 repository, like most on GitHub, is therefore checked out into a new SHA-256 repository, and the fetch fails.\n\n\
                  Nothing breaks before the runner's Git is 3.0, and a later release of the action may solve it. That is why this is a note, off by default, with one finding per file. It stays silent when `GIT_DEFAULT_HASH` or an earlier step sets the format.",
        fixes: &[
            FixTemplate {
                id: "config-step",
                text: "add a step before `actions/checkout`: `run: git config --global init.defaultObjectFormat sha1`; on a self-hosted runner, run it once for the runner's user",
                replacement: None,
                min_git: ALL_GIT,
            },
            FixTemplate {
                id: "env",
                text: "set `GIT_DEFAULT_HASH: sha1` under `env:` of the workflow; this also decides what every other `git init` in it creates",
                replacement: None,
                min_git: ALL_GIT,
            },
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - uses: actions/checkout@v7\n      - run: make\n",
            ),
            Example::fires(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - uses: actions/checkout@v7\n      - run: git config --global init.defaultObjectFormat sha1\n",
            ),
            Example::fires(
                "action.yml",
                "runs:\n  using: composite\n  steps:\n    - uses: \"actions/checkout@v4\"\n",
            ),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      - run: git config --global init.defaultObjectFormat sha1\n      - uses: actions/checkout@v7\n",
            ),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\nenv:\n  GIT_DEFAULT_HASH: sha1\njobs:\n  a:\n    steps:\n      - uses: actions/checkout@v7\n",
            ),
            Example::silent(
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  a:\n    steps:\n      # - uses: actions/checkout@v7\n      - uses: actions/setup-node@v6\n",
            ),
        ],
    },
};

#[cfg(test)]
mod tests {
    use crate::config::Policy;
    use crate::engine::scan_text_with;

    #[test]
    fn one_finding_per_file_and_pins_per_job() {
        let step = "      - uses: actions/checkout@v7\n";
        let pin = "      - run: git config --global init.defaultObjectFormat sha1\n";
        let t = format!(
            "on: push\njobs:\n  a:\n    steps:\n{pin}{step}  b:\n    steps:\n{step}{step}  c:\n    env:\n      GIT_DEFAULT_HASH: sha1\n    steps:\n{step}"
        );
        let f = scan_text_with(".github/workflows/a.yml", &t, &Policy::all_on());
        let f: Vec<_> = f.iter().filter(|f| f.code == "G3801").collect();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].start.line, f[0].start.column), (9, 15));
        assert!(f[0].message.contains("(1 more use in this file)"));
    }
}
