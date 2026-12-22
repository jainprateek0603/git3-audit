//! Scan engine: discover → load → classify → prefilter → extract → analyze →
//! rules → findings (policy, suppression). Output is deterministic.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use std::panic::{self, AssertUnwindSafe};

use rayon::prelude::*;

use crate::analyze;
use crate::classify::{self, FileKind};
use crate::config::Policy;
use crate::discover::{self, DiscoverOptions, TreeFact};
use crate::extract::{self, Extracted};
use crate::rules::{self, FileCtx, Finding, Rule, Sink, UnitCtx};
use crate::source::Source;
use crate::{Error, source};

mod findings;
mod prefilter;
mod sourced;

pub use prefilter::{DEFAULT_ANCHORS, Prefilter};
pub use sourced::{Inherited, Sourced};

/// Options for one scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Root of the tree to scan.
    pub root: PathBuf,
    pub discover: DiscoverOptions,
    pub policy: Policy,
}

impl ScanOptions {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        ScanOptions {
            root: root.into(),
            discover: DiscoverOptions::default(),
            policy: Policy::default(),
        }
    }
}

/// Findings removed by policy, per mechanism (report transparency, arch §6.6).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Suppressed {
    /// `[[ignore]]` entries in the config.
    pub config: usize,
    /// `git3-audit: ignore[…]` directives.
    pub inline: usize,
}

/// A finding that policy removed, and why.
#[derive(Debug, Clone)]
pub struct SuppressedFinding {
    pub finding: Finding,
    pub by: SuppressedBy,
    /// The config entry's `reason`, or the text after the directive.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuppressedBy {
    Config,
    Inline,
}

/// Result of one scan.
#[derive(Debug, Default)]
pub struct ScanReport {
    /// Files loaded and classified as something the scanner reads.
    pub files_scanned: usize,
    /// Scanned files per kind (`FileKind::name`).
    pub by_kind: BTreeMap<&'static str, usize>,
    /// Files not scanned, by reason (coverage footer).
    pub skipped: BTreeMap<&'static str, usize>,
    /// Scanned files decoded lossily (invalid UTF-8).
    pub lossy: usize,
    /// Scanned files without any prefilter anchor (not extracted).
    pub no_anchor: usize,
    /// Execution units and regions extracted.
    pub units: usize,
    pub regions: usize,
    /// git invocations found; how many were parse-degraded (lexer fallback,
    /// parse error, approximate spans: corpus metric R3, target ≤ 2%); how
    /// many call git through a variable (`"$GIT" …`).
    pub git_calls: usize,
    pub git_calls_degraded: usize,
    pub git_calls_dynamic: usize,
    pub events: usize,
    pub tree_facts: Vec<TreeFact>,
    /// Problems that are not findings (parse fallbacks, limits, internal errors).
    pub diagnostics: Vec<FileDiag>,
    /// Findings, sorted by path, line, column, rule.
    pub findings: Vec<Finding>,
    pub suppressed: Suppressed,
    /// The findings counted in `suppressed`, in the same order as `findings`.
    pub suppressed_findings: Vec<SuppressedFinding>,
    /// Findings under `min_confidence` (not shown).
    pub below_confidence: usize,
    /// Rules that ran (enabled by policy), and rules the config turned off.
    pub rules_run: usize,
    pub rules_off: usize,
    /// Scanned files the parser could not read completely (YAML fallback or
    /// limits; each has a diagnostic).
    pub partly_parsed: usize,
}

/// A diagnostic attached to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiag {
    pub path: String,
    pub code: &'static str,
    pub message: String,
}

/// A file ready for extraction.
#[derive(Debug)]
pub struct LoadedFile {
    pub rel: String,
    pub kind: FileKind,
    pub source: Source,
}

/// Scan a tree. Never executes git or repository code.
///
/// Per file (in parallel): load → classify → prefilter → extract. Each file
/// runs under `catch_unwind`: a panic becomes an `internal` diagnostic for
/// that file and the scan continues (T5). Results are merged in path order.
pub fn scan(options: &ScanOptions) -> Result<ScanReport, Error> {
    scan_with(options, rules::RULES)
}

/// [`scan`] with an explicit rule set (tests, `xtask corpus`).
pub fn scan_with(options: &ScanOptions, all_rules: &[&dyn Rule]) -> Result<ScanReport, Error> {
    let rules: Vec<&dyn Rule> = all_rules
        .iter()
        .copied()
        .filter(|r| !options.policy.is_off(r.meta().code))
        .collect();
    let policy = &options.policy;
    let found = discover::walk(&options.root, &options.discover)?;
    let mut report = ScanReport {
        tree_facts: found.tree_facts,
        rules_run: rules.len(),
        rules_off: all_rules.len() - rules.len(),
        ..ScanReport::default()
    };
    for (skip, n) in &found.skipped {
        *report.skipped.entry(skip.as_str()).or_default() += n;
    }
    let pre = Prefilter::default();
    let max = options.discover.max_file_bytes;
    let outcomes: Vec<Outcome> = found
        .files
        .par_iter()
        .map(|cand| {
            panic::catch_unwind(AssertUnwindSafe(|| {
                process(cand, &options.root, max, &pre, &rules, policy)
            }))
            .unwrap_or_else(|p| Outcome::Panicked(panic_message(&p)))
        })
        .collect();
    for (cand, out) in found.files.iter().zip(outcomes) {
        match out {
            Outcome::Skipped(reason) => *report.skipped.entry(reason).or_default() += 1,
            Outcome::Scanned(f) => {
                report.files_scanned += 1;
                *report.by_kind.entry(f.kind.name()).or_default() += 1;
                report.lossy += usize::from(f.lossy);
                match f.extracted {
                    None => report.no_anchor += 1,
                    Some((ex, stats)) => {
                        report.units += ex.units.len();
                        report.regions += ex.regions().count();
                        report.git_calls += stats.git_calls;
                        report.git_calls_degraded += stats.degraded;
                        report.git_calls_dynamic += stats.dynamic;
                        report.events += stats.events;
                        report.partly_parsed += usize::from(!ex.diags.is_empty());
                        for d in ex.diags.into_iter().chain(stats.diags) {
                            report.diagnostics.push(FileDiag {
                                path: cand.rel.clone(),
                                code: d.code,
                                message: d.message,
                            });
                        }
                        report.suppressed.config += stats.removed.config;
                        report.suppressed.inline += stats.removed.inline;
                        report.below_confidence += stats.removed.below_confidence;
                        report.findings.extend(stats.findings);
                        report.suppressed_findings.extend(stats.suppressed);
                    }
                }
            }
            Outcome::Panicked(msg) => {
                *report.skipped.entry("internal-error").or_default() += 1;
                report.diagnostics.push(FileDiag {
                    path: cand.rel.clone(),
                    code: "internal",
                    message: format!("internal error, file skipped: {msg}"),
                });
            }
        }
    }
    // Candidates are path-sorted and each file's findings are sorted: the
    // concatenation is already in report order.
    debug_assert!(
        report
            .findings
            .windows(2)
            .all(|w| w[0].sort_key() <= w[1].sort_key())
    );
    Ok(report)
}

enum Outcome {
    Skipped(&'static str),
    Scanned(Scanned),
    Panicked(String),
}

struct Scanned {
    kind: FileKind,
    lossy: bool,
    /// `None`: no prefilter anchor, extraction skipped.
    extracted: Option<(Extracted, Stats)>,
}

#[derive(Default)]
struct Stats {
    git_calls: usize,
    degraded: usize,
    dynamic: usize,
    events: usize,
    findings: Vec<Finding>,
    suppressed: Vec<SuppressedFinding>,
    removed: findings::Removed,
    diags: Vec<extract::Diag>,
}

fn process(
    cand: &discover::FileCandidate,
    root: &Path,
    max: u64,
    pre: &Prefilter,
    rules: &[&dyn Rule],
    policy: &Policy,
) -> Outcome {
    match load(cand, max) {
        Ok(f) => {
            let sourced = Sourced::new(Some(root), &f.rel, f.kind, &f.source.text, max);
            Outcome::Scanned(check(&f, &sourced, pre, rules, policy))
        }
        Err(reason) => Outcome::Skipped(reason),
    }
}

/// Findings of every rule in one in-memory file, default policy.
#[cfg(test)]
pub(crate) fn scan_text(rel: &str, text: &str) -> Vec<Finding> {
    let source = Source::from_bytes(text.as_bytes().to_vec()).unwrap();
    let f = LoadedFile {
        rel: rel.into(),
        kind: classify::classify(rel, text.as_bytes()).unwrap(),
        source,
    };
    let sourced = Sourced::new(None, &f.rel, f.kind, &f.source.text, 0);
    let done = check(
        &f,
        &sourced,
        &Prefilter::default(),
        rules::RULES,
        &Policy::default(),
    );
    done.extracted
        .map(|(_, stats)| stats.findings)
        .unwrap_or_default()
}

/// Prefilter, extract, analyse and run the rules on one loaded file.
fn check(
    f: &LoadedFile,
    sourced: &Sourced<'_>,
    pre: &Prefilter,
    rules: &[&dyn Rule],
    policy: &Policy,
) -> Scanned {
    // A gitconfig alias (`wc = whatchanged`) has no anchor in its text.
    let read = f.kind == FileKind::GitConfig || pre.hit(&f.source.text);
    let extracted = read.then(|| {
        let ex = extract::extract(f.kind, &f.source);
        let mut stats = Stats::default();
        let ctx = FileCtx {
            rel: &f.rel,
            kind: f.kind,
            source: &f.source,
        };
        let mut sink = Sink::default();
        for rule in rules {
            rule.check_file(&ctx, &mut sink);
        }
        for (i, unit) in ex.units.iter().enumerate() {
            let uf = analyze::analyze_unit(unit);
            for facts in &uf.regions {
                stats.git_calls += facts.git_calls.len();
                stats.degraded += facts.git_calls.iter().filter(|g| g.degraded).count();
                stats.dynamic += facts.git_calls.iter().filter(|g| g.dynamic_exe).count();
            }
            stats.events += uf.events.len();
            sink.unit = Some(i);
            let uctx = UnitCtx {
                unit,
                facts: &uf,
                sourced,
            };
            for rule in rules {
                rule.check_unit(&ctx, &uctx, &mut sink);
            }
        }
        let done = findings::finish(&f.rel, &f.source, &ex.units, sink.hits, rules, policy);
        stats.findings = done.findings;
        stats.suppressed = done.suppressed;
        stats.removed = done.removed;
        stats.diags = done.diags;
        (ex, stats)
    });
    Scanned {
        kind: f.kind,
        lossy: f.source.lossy,
        extracted,
    }
}

fn panic_message(p: &Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

/// Load and classify one candidate. Files whose extension already rules them
/// out are not read at all; others are read so the shebang (and `runs:` for
/// `action.yml`) can decide.
fn load(cand: &discover::FileCandidate, max: u64) -> Result<LoadedFile, &'static str> {
    let by_path = classify::classify(&cand.rel, b"");
    let name = cand.rel.rsplit('/').next().unwrap_or(&cand.rel);
    let has_ext = name.trim_start_matches('.').contains('.');
    if by_path.is_none() && has_ext {
        return Err("unclassified");
    }
    if by_path == Some(FileKind::Docs) {
        return Err("docs");
    }
    let source = Source::load(&cand.abs, max).map_err(source::Skip::as_str)?;
    let head = &source.text.as_bytes()[..source.text.len().min(4096)];
    match classify::classify(&cand.rel, head) {
        Some(FileKind::Docs) => Err("docs"),
        Some(kind) => Ok(LoadedFile {
            rel: cand.rel.clone(),
            kind,
            source,
        }),
        None => Err("unclassified"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test suite's shared library decides what `git init` creates.
    #[test]
    fn sourced_files_set_defaults() {
        let test = "#!/bin/sh\n. \"$(dirname \"$0\")/lib/testlib.sh\"\n\
                    git init a\ngit -C a log master\n\
                    git init --bare b\ngit -C b gc\n";
        let codes = |lib: Option<&str>| -> Vec<&'static str> {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("t/lib")).unwrap();
            std::fs::write(dir.path().join("t/a.sh"), test).unwrap();
            if let Some(lib) = lib {
                std::fs::write(dir.path().join("t/lib/testlib.sh"), ". ./more.sh\n").unwrap();
                std::fs::write(dir.path().join("t/lib/more.sh"), lib).unwrap();
            }
            let r = scan(&ScanOptions::new(dir.path())).unwrap();
            r.findings.iter().map(|f| f.code).collect()
        };
        assert_eq!(codes(None), ["G3301", "G3601"]);
        assert_eq!(codes(Some("echo git\n")), ["G3301", "G3601"]);
        assert_eq!(
            codes(Some("git config --global safe.bareRepository all\n")),
            ["G3301"]
        );
        assert_eq!(
            codes(Some("git config --global init.defaultBranch master\n")),
            ["G3601"]
        );
    }

    #[test]
    fn sourced_helper_makes_the_remote() {
        let test = "#!/bin/sh\n. ./lib.sh\ngit init a\ncd a\n\
                    git remote add origin \"$GITSERVER_URL/r\"\ngit fetch origin\n";
        let n = |lib: &str| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("a.sh"), test).unwrap();
            std::fs::write(dir.path().join("lib.sh"), lib).unwrap();
            let r = scan(&ScanOptions::new(dir.path())).unwrap();
            r.findings.iter().filter(|f| f.code == "G3701").count()
        };
        assert_eq!(n("echo git\n"), 1);
        assert_eq!(n("setup() { git init --bare \"$1.git\"; }\n"), 0);
        assert_eq!(n("export GIT_DEFAULT_HASH=sha1\n"), 0);
    }

    #[test]
    fn counts_kinds_and_skips() {
        let dir = tempfile::tempdir().unwrap();
        let w = |p: &str, b: &[u8]| {
            let path = dir.path().join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b).unwrap();
        };
        w(".github/workflows/ci.yml", b"on: push\n");
        w("deploy", b"#!/bin/sh\ngit init\n");
        w("notes", b"plain text, no shebang\n");
        w("logo.png", b"\x89PNG\0\0");
        w("README.md", b"# x\n");
        w("bin.sh", b"\0\0\0");
        w("bad.sh", b"echo \xff git\n");
        let r = scan(&ScanOptions::new(dir.path())).unwrap();
        assert_eq!(r.files_scanned, 3);
        assert_eq!(r.by_kind["shell"], 2);
        assert_eq!(r.by_kind["github-workflow"], 1);
        assert_eq!(r.skipped["unclassified"], 2, "logo.png unread, notes read");
        assert_eq!(r.skipped["docs"], 1);
        assert_eq!(r.skipped["binary"], 1);
        assert_eq!(r.lossy, 1);
        assert_eq!(r.no_anchor, 1, "ci.yml has no git anchor");
        assert_eq!(r.regions, 2, "deploy + bad.sh");
        assert_eq!(r.git_calls, 1, "deploy: git init");
    }

    #[test]
    fn yaml_fallback_is_a_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let wf = dir.path().join(".github/workflows");
        std::fs::create_dir_all(&wf).unwrap();
        std::fs::write(
            wf.join("a.yml"),
            "jobs:\n  x: [\n  ]\n  steps:\n    - run: git init\n",
        )
        .unwrap();
        let r = scan(&ScanOptions::new(dir.path())).unwrap();
        assert_eq!(r.diagnostics.len(), 1);
        assert_eq!(r.diagnostics[0].code, "yaml-parse");
        assert_eq!(r.diagnostics[0].path, ".github/workflows/a.yml");
        assert_eq!(r.regions, 1);
        assert_eq!(
            (r.git_calls, r.git_calls_degraded),
            (1, 1),
            "fallback is degraded"
        );
        assert_eq!(r.partly_parsed, 1);
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    use crate::config::{Config, FailOn};
    use crate::rules::{
        At, Confidence, FixTemplate, Hit, Premise, PremiseStatus, RuleMeta, Severity,
    };
    use crate::version::GitVersion;

    /// Flags every `git init` (test only).
    struct InitRule;
    static INIT: RuleMeta = RuleMeta {
        code: "G3998",
        slug: "test-init",
        title: "test: git init",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        change: crate::rules::change::SHA256,
        explain: "test",
        fixes: &[
            FixTemplate {
                id: "flag",
                text: "add `--object-format=sha1`",
                replacement: None,
                min_git: GitVersion::new(2, 27, 0),
            },
            FixTemplate {
                id: "portable",
                text: "use `git -c init.defaultObjectFormat=sha1 init`",
                replacement: None,
                min_git: GitVersion::new(1, 0, 0),
            },
        ],
        premise: Premise::NotApplicable("test rule"),
        examples: &[],
    };
    impl Rule for InitRule {
        fn meta(&self) -> &'static RuleMeta {
            &INIT
        }
        fn check_unit(&self, _f: &FileCtx<'_>, u: &UnitCtx<'_>, sink: &mut Sink) {
            for (region, facts) in u.facts.regions.iter().enumerate() {
                for g in &facts.git_calls {
                    if g.sub_text() == Some("init") {
                        sink.push(Hit {
                            code: INIT.code,
                            at: At::Region {
                                region,
                                span: g.span.clone(),
                            },
                            message: "`git init` without an object format".into(),
                            minus: u8::from(g.degraded),
                            fix: None,
                            related: Vec::new(),
                            severity: None,
                        });
                    }
                }
            }
        }
    }
    static RULE: InitRule = InitRule;

    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (p, t) in files {
            let path = dir.path().join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, t).unwrap();
        }
        dir
    }

    fn run(dir: &tempfile::TempDir, toml: &str, min_git: Option<GitVersion>) -> ScanReport {
        let cfg = Config::parse(toml, "t.toml").unwrap();
        let (mut policy, w) = Policy::from_config(&cfg, "t.toml", &[&RULE]).unwrap();
        assert!(w.is_empty(), "{w:?}");
        if let Some(v) = min_git {
            policy.min_git = v;
        }
        let mut o = ScanOptions::new(dir.path());
        o.policy = policy;
        scan_with(&o, &[&RULE]).unwrap()
    }

    fn fixture() -> tempfile::TempDir {
        tree(&[
            (
                ".github/workflows/ci.yml",
                "on: push\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          git init site\n          cd site\n",
            ),
            ("legacy/old.sh", "git init\n"),
            (
                "scripts/a.sh",
                "#!/bin/sh\ngit init repo # git3-audit: ignore[G3998] mirror stays sha1\n# git3-audit: ignore[test-init] next line\ngit init two\ngit init three\n",
            ),
        ])
    }

    #[test]
    fn findings_policy_and_suppression() {
        let dir = fixture();
        let r = run(
            &dir,
            "[[ignore]]\nrules = [\"G3998\"]\npaths = [\"legacy/\"]\n",
            None,
        );
        let at: Vec<_> = r
            .findings
            .iter()
            .map(|f| (f.path.as_str(), f.start.line, f.start.column, f.end.column))
            .collect();
        assert_eq!(
            at,
            [
                (".github/workflows/ci.yml", 7, 11, 24),
                ("scripts/a.sh", 5, 1, 15)
            ]
        );
        assert_eq!(
            r.suppressed,
            Suppressed {
                config: 1,
                inline: 2
            }
        );
        let f = &r.findings[0];
        assert_eq!(f.snippet.text, "          git init site");
        assert_eq!(&f.snippet.text[f.snippet.span.clone()], "git init site");
        assert_eq!(
            f.fix.unwrap().id,
            "portable",
            "2.25 < 2.27: flag fix unusable"
        );
        assert_eq!(f.also[0].id, "flag");
        assert_eq!(f.fingerprint.len(), 32);
        assert_eq!(r.rules_run, 1);
    }

    #[test]
    fn rule_off_severity_and_min_git() {
        let dir = fixture();
        let r = run(&dir, "[rules]\nG3998 = \"off\"\n", None);
        assert!(r.findings.is_empty());
        assert_eq!((r.rules_run, r.rules_off), (0, 1));
        let r = run(
            &dir,
            "[rules]\ntest-init = { severity = \"note\" }\n",
            Some(GitVersion::new(2, 30, 0)),
        );
        assert!(r.findings.iter().all(|f| f.severity == Severity::Note));
        assert_eq!(r.findings[0].fix.unwrap().id, "flag");
        assert!(!FailOn::Error.fails(r.findings[0].severity));
    }

    #[test]
    fn crashed_file_is_counted_as_not_scanned() {
        struct Crash;
        impl Rule for Crash {
            fn meta(&self) -> &'static RuleMeta {
                &INIT
            }
            fn check_file(&self, _f: &FileCtx<'_>, _s: &mut Sink) {
                panic!("boom");
            }
        }
        let dir = tree(&[("a.sh", "git init\n")]);
        let r = scan_with(&ScanOptions::new(dir.path()), &[&Crash]).unwrap();
        assert_eq!((r.files_scanned, r.skipped["internal-error"]), (0, 1));
        assert_eq!(r.diagnostics[0].code, "internal");
        assert!(crate::report::human::footer(&r).contains("not scanned: internal-error 1\n"));
    }

    #[test]
    fn confidence_drops_for_degraded_regions() {
        // `[` makes saphyr reject the file: line fallback, degraded regions.
        let dir = tree(&[(
            ".github/workflows/a.yml",
            "jobs:\n  x: [\n  ]\n  steps:\n    - run: git init\n",
        )]);
        let r = run(&dir, "", None);
        assert_eq!(r.findings.len(), 0);
        assert_eq!(
            r.below_confidence, 1,
            "high - degraded fact - degraded region"
        );
        let r = run(&dir, "min_confidence = \"low\"\n", None);
        assert_eq!(r.findings[0].confidence, Confidence::Low);
    }

    #[test]
    fn fingerprints_survive_line_moves() {
        let a = tree(&[("s.sh", "git init x\ngit init x\n")]);
        let b = tree(&[("s.sh", "echo moved\n\ngit init   x\ngit init x\n")]);
        let fa: Vec<_> = run(&a, "", None)
            .findings
            .into_iter()
            .map(|f| f.fingerprint)
            .collect();
        let fb: Vec<_> = run(&b, "", None)
            .findings
            .into_iter()
            .map(|f| f.fingerprint)
            .collect();
        assert_eq!(fa.len(), 2);
        assert_ne!(fa[0], fa[1], "occurrence index separates duplicates");
        assert_eq!(fa, fb);
    }

    #[test]
    fn report_snapshots() {
        let dir = fixture();
        let r = run(&dir, "", None);
        insta::assert_snapshot!("human", crate::report::human::render(&r, false));
        // The version is masked, so a version bump leaves the snapshot alone.
        let json = crate::report::json::render(&r).replace(
            concat!("\"version\": \"", env!("CARGO_PKG_VERSION"), "\""),
            "\"version\": \"[version]\"",
        );
        insta::assert_snapshot!("json", json);
    }

    #[test]
    fn directive_diagnostics_only_where_findings() {
        let dir = tree(&[
            ("quiet.sh", "# git3-audit: ignore\necho hi git\n"),
            ("loud.sh", "git init # git3-audit: ignore\n"),
        ]);
        let r = run(&dir, "", None);
        let d: Vec<_> = r
            .diagnostics
            .iter()
            .map(|d| (d.path.as_str(), d.code))
            .collect();
        assert_eq!(d, [("loud.sh", "blanket-ignore")]);
        assert_eq!(r.suppressed.inline, 1);
    }

    #[test]
    fn json_matches_published_schema() {
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/schema/report-v1.json")).unwrap();
        let dir = fixture();
        std::fs::write(dir.path().join("bad.sh"), b"git init \xff\n").unwrap();
        let r = run(&dir, "min_confidence = \"low\"\n", None);
        assert!(!r.findings.is_empty());
        let mut v: serde_json::Value =
            serde_json::from_str(&crate::report::json::render(&r)).unwrap();
        crate::report::json::validate(&schema, &schema, &v, "$").unwrap();
        // The validator rejects what the schema forbids.
        v["findings"][0]["extra"] = 1.into();
        assert!(crate::report::json::validate(&schema, &schema, &v, "$").is_err());
        v["findings"][0].as_object_mut().unwrap().remove("extra");
        v["findings"][0]["severity"] = "fatal".into();
        assert!(crate::report::json::validate(&schema, &schema, &v, "$").is_err());
        v["findings"][0]["severity"] = "error".into();
        v["findings"][0]["fingerprint"] = "XYZ".into();
        assert!(crate::report::json::validate(&schema, &schema, &v, "$").is_err());
    }
}
