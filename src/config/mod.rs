//! Configuration: `.git3-audit.toml` schema (`deny_unknown_fields`) and precedence merge
//! of defaults, config file and command-line flags (arch §6.6).
//!
//! The scanned tree's own config is untrusted (T9): `--config <trusted>`
//! replaces it and `--no-config` ignores it.
//!
//! ```toml
//! min_git_version = "2.25"
//! fail_on = "error"           # error | warning | note | never
//! min_confidence = "medium"   # high | medium | low
//!
//! [rules]
//! G3204 = "off"
//! G3101 = { severity = "note" }
//!
//! [[ignore]]
//! rules = ["G3101"]           # empty or missing: every rule
//! paths = ["legacy/**"]
//! reason = "removed in Q2"
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;

use crate::Error;
use crate::rules::{Confidence, Rule, Severity};
use crate::suppress::baseline::Baseline;
use crate::version::{DEFAULT_MIN_GIT, GitVersion};

/// File name looked up at the scan root.
pub const CONFIG_FILE: &str = ".git3-audit.toml";

/// `fail_on` / `--fail-on`: lowest severity that makes `scan` exit 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FailOn {
    Error,
    Warning,
    Note,
    Never,
}

impl FailOn {
    /// Does a finding of `sev` fail the run?
    pub fn fails(self, sev: Severity) -> bool {
        match self {
            FailOn::Error => sev >= Severity::Error,
            FailOn::Warning => sev >= Severity::Warning,
            FailOn::Note => true,
            FailOn::Never => false,
        }
    }
}

impl FromStr for FailOn {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "error" => Ok(FailOn::Error),
            "warning" => Ok(FailOn::Warning),
            "note" => Ok(FailOn::Note),
            "never" => Ok(FailOn::Never),
            _ => Err(format!("expected error, warning, note or never, got {s:?}")),
        }
    }
}

impl FromStr for Confidence {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "high" => Ok(Confidence::High),
            "medium" => Ok(Confidence::Medium),
            "low" => Ok(Confidence::Low),
            _ => Err(format!("expected high, medium or low, got {s:?}")),
        }
    }
}

/// The TOML file as written.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub min_git_version: Option<String>,
    pub fail_on: Option<FailOn>,
    pub min_confidence: Option<Confidence>,
    #[serde(default)]
    pub rules: BTreeMap<String, RuleSetting>,
    #[serde(default)]
    pub ignore: Vec<toml::Spanned<IgnoreEntry>>,
}

/// `G3204 = "off"` or `G3101 = { severity = "note" }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum RuleSetting {
    Toggle(Toggle),
    Table(RuleTable),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Toggle {
    On,
    Off,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleTable {
    pub enabled: Option<bool>,
    pub severity: Option<Severity>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IgnoreEntry {
    #[serde(default)]
    pub rules: Vec<String>,
    pub paths: Vec<String>,
    pub reason: Option<String>,
    /// 1-based line in the file.
    #[serde(skip)]
    line: usize,
}

impl Config {
    /// Parse TOML; `origin` names the file in errors.
    pub fn parse(text: &str, origin: &str) -> Result<Config, Error> {
        let mut config: Config =
            toml::from_str(text).map_err(|e| Error::Usage(format!("{origin}: {e}")))?;
        for entry in &mut config.ignore {
            let start = entry.span().start.min(text.len());
            entry.get_mut().line = text.as_bytes()[..start]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
                + 1;
        }
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Config, Error> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        Config::parse(&text, &path.display().to_string())
    }
}

/// Which config file to use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ConfigSource {
    /// `<root>/.git3-audit.toml` if present.
    #[default]
    Discover,
    /// `--config <file>`.
    File(PathBuf),
    /// `--no-config`.
    None,
}

/// Command-line overrides; `None` keeps the config or default value.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub min_git: Option<GitVersion>,
    pub fail_on: Option<FailOn>,
    pub min_confidence: Option<Confidence>,
    pub no_inline_ignores: bool,
    pub report_unused_ignores: bool,
    pub deny_blanket_ignores: bool,
}

/// Resolved settings the engine and `scan` use.
#[derive(Debug, Clone)]
pub struct Policy {
    pub min_git: GitVersion,
    pub fail_on: FailOn,
    pub min_confidence: Confidence,
    pub inline_ignores: bool,
    /// `--report-unused-ignores`.
    pub report_unused_ignores: bool,
    /// `--deny-blanket-ignores`.
    pub deny_blanket_ignores: bool,
    /// Known findings to hide (`--baseline`).
    pub baseline: Option<Baseline>,
    /// Config file used, for the report.
    pub config_path: Option<PathBuf>,
    rules: BTreeMap<&'static str, RulePolicy>,
    ignores: Vec<PathIgnore>,
}

#[derive(Debug, Clone, Copy, Default)]
struct RulePolicy {
    off: bool,
    severity: Option<Severity>,
}

#[derive(Debug, Clone)]
pub struct PathIgnore {
    /// Rule codes; empty means every rule.
    rules: Vec<&'static str>,
    globs: GlobSet,
    /// `globs` as written.
    paths: Vec<String>,
    line: usize,
    pub reason: Option<String>,
}

/// A part of an `[[ignore]]` entry that matched a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IgnorePart {
    Rule(&'static str),
    /// Number of the entry's path.
    Path(usize),
}

/// Parts in use, with the number of their entry.
pub type IgnoreUse = BTreeSet<(usize, IgnorePart)>;

impl Default for Policy {
    fn default() -> Self {
        Policy {
            min_git: DEFAULT_MIN_GIT,
            fail_on: FailOn::Error,
            min_confidence: Confidence::Medium,
            inline_ignores: true,
            report_unused_ignores: false,
            deny_blanket_ignores: false,
            baseline: None,
            config_path: None,
            rules: BTreeMap::new(),
            ignores: Vec::new(),
        }
    }
}

impl Policy {
    /// Load the config named by `source` and merge: flag > file > default.
    /// Returns warnings (unknown rule IDs) for stderr.
    pub fn resolve(
        root: &Path,
        source: &ConfigSource,
        over: &Overrides,
        rules: &[&dyn Rule],
    ) -> Result<(Policy, Vec<String>), Error> {
        let (config, path) = match source {
            ConfigSource::None => (Config::default(), None),
            ConfigSource::File(p) => (Config::load(p)?, Some(p.clone())),
            ConfigSource::Discover => {
                let p = root.join(CONFIG_FILE);
                if p.is_file() {
                    (Config::load(&p)?, Some(p))
                } else {
                    (Config::default(), None)
                }
            }
        };
        let origin = path
            .as_ref()
            .map_or_else(|| CONFIG_FILE.to_string(), |p| p.display().to_string());
        let (mut policy, warnings) = Policy::from_config(&config, &origin, rules)?;
        policy.config_path = path;
        if let Some(v) = over.min_git {
            policy.min_git = v;
        }
        if let Some(f) = over.fail_on {
            policy.fail_on = f;
        }
        if let Some(c) = over.min_confidence {
            policy.min_confidence = c;
        }
        if over.no_inline_ignores {
            policy.inline_ignores = false;
        }
        policy.report_unused_ignores = over.report_unused_ignores;
        policy.deny_blanket_ignores = over.deny_blanket_ignores;
        Ok((policy, warnings))
    }

    /// Validate and compile one config.
    pub fn from_config(
        config: &Config,
        origin: &str,
        rules: &[&dyn Rule],
    ) -> Result<(Policy, Vec<String>), Error> {
        let mut policy = Policy::default();
        let mut warnings = Vec::new();
        if let Some(v) = &config.min_git_version {
            policy.min_git = v
                .parse()
                .map_err(|e| Error::Usage(format!("{origin}: min_git_version: {e}")))?;
        }
        if let Some(f) = config.fail_on {
            policy.fail_on = f;
        }
        if let Some(c) = config.min_confidence {
            policy.min_confidence = c;
        }
        let code_of = |id: &str, warnings: &mut Vec<String>| {
            let code = crate::rules::find(rules, id).map(|r| r.meta().code);
            if code.is_none() {
                warnings.push(format!("{origin}: unknown rule {id:?} (ignored)"));
            }
            code
        };
        for (id, setting) in &config.rules {
            let Some(code) = code_of(id, &mut warnings) else {
                continue;
            };
            let p = policy.rules.entry(code).or_default();
            match setting {
                RuleSetting::Toggle(t) => p.off = *t == Toggle::Off,
                RuleSetting::Table(t) => {
                    p.off = t.enabled == Some(false);
                    p.severity = t.severity;
                }
            }
        }
        for (i, entry) in config.ignore.iter().enumerate() {
            let entry = entry.get_ref();
            if entry.paths.is_empty() {
                return Err(Error::Usage(format!(
                    "{origin}: ignore[{i}]: `paths` must not be empty"
                )));
            }
            let mut set = GlobSetBuilder::new();
            for pat in &entry.paths {
                set.add(glob(pat).map_err(|e| {
                    Error::Usage(format!("{origin}: ignore[{i}]: bad glob {pat:?}: {e}"))
                })?);
            }
            let globs = set
                .build()
                .map_err(|e| Error::Usage(format!("{origin}: ignore[{i}]: {e}")))?;
            let mut codes = Vec::new();
            let mut any_unknown = false;
            for id in &entry.rules {
                match code_of(id, &mut warnings) {
                    Some(c) => codes.push(c),
                    None => any_unknown = true,
                }
            }
            // Only unknown IDs: the entry must not widen to "every rule".
            if any_unknown && codes.is_empty() {
                continue;
            }
            policy.ignores.push(PathIgnore {
                rules: codes,
                globs,
                paths: entry.paths.clone(),
                line: entry.line,
                reason: entry.reason.clone(),
            });
        }
        Ok((policy, warnings))
    }

    /// Is the rule turned off?
    pub fn is_off(&self, code: &str) -> bool {
        self.rules.get(code).is_some_and(|p| p.off)
    }

    /// Severity after a `[rules]` override.
    pub fn severity(&self, code: &str, default: Severity) -> Severity {
        self.rules
            .get(code)
            .and_then(|p| p.severity)
            .unwrap_or(default)
    }

    /// The `[[ignore]]` entry that covers `code` at `path` (scan-root relative, `/`).
    pub fn path_ignore(&self, code: &str, path: &str) -> Option<&PathIgnore> {
        self.ignores
            .iter()
            .find(|ig| (ig.rules.is_empty() || ig.rules.contains(&code)) && ig.globs.is_match(path))
    }

    /// Does the config have `[[ignore]]` entries?
    pub fn has_path_ignores(&self) -> bool {
        !self.ignores.is_empty()
    }

    /// Note every part of every entry that covers `code` at `path`, also when
    /// [`Policy::path_ignore`] takes another entry.
    pub fn mark_ignores(&self, code: &'static str, path: &str, used: &mut IgnoreUse) {
        for (i, ig) in self.ignores.iter().enumerate() {
            if !ig.rules.is_empty() && !ig.rules.contains(&code) {
                continue;
            }
            for glob in ig.globs.matches(path) {
                used.insert((i, IgnorePart::Path(glob)));
                used.insert((i, IgnorePart::Rule(code)));
            }
        }
    }

    /// Entries, and rules and paths in them, that matched no finding: a
    /// message each. Nothing is said about rules that are off and about
    /// entries for `unread` files, because nobody looked.
    pub fn unused_ignores(&self, used: &IgnoreUse, unread: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        for (i, ig) in self.ignores.iter().enumerate() {
            let all_off = !ig.rules.is_empty() && ig.rules.iter().all(|c| self.is_off(c));
            if all_off || unread.iter().any(|p| ig.globs.is_match(p)) {
                continue;
            }
            let unused = |part| !used.contains(&(i, part));
            let rules: Vec<&str> = ig
                .rules
                .iter()
                .copied()
                .filter(|c| unused(IgnorePart::Rule(c)) && !self.is_off(c))
                .collect();
            let paths: Vec<String> = (0..ig.paths.len())
                .filter(|p| unused(IgnorePart::Path(*p)))
                .map(|p| format!("`{}`", ig.paths[p]))
                .collect();
            let line = ig.line;
            if paths.len() == ig.paths.len() {
                let rules = if ig.rules.is_empty() {
                    "every rule".to_string()
                } else {
                    ig.rules.join(", ")
                };
                out.push(format!(
                    "line {line}: this [[ignore]] entry matches no finding ({rules} in {})",
                    paths.join(", ")
                ));
                continue;
            }
            if !rules.is_empty() {
                out.push(format!(
                    "line {line}: rules of this [[ignore]] entry that match no finding: {}",
                    rules.join(", ")
                ));
            }
            if !paths.is_empty() {
                out.push(format!(
                    "line {line}: paths of this [[ignore]] entry that match no finding: {}",
                    paths.join(", ")
                ));
            }
        }
        out
    }
}

/// gitignore-like: a pattern without `/` matches at any depth; `*` stays
/// inside one path component.
fn glob(pat: &str) -> Result<globset::Glob, globset::Error> {
    let p = pat.strip_prefix('/').unwrap_or(pat);
    let p = if pat.contains('/') {
        p.to_string()
    } else {
        format!("**/{p}")
    };
    let p = if p.ends_with('/') {
        format!("{p}**")
    } else {
        p
    };
    GlobBuilder::new(&p).literal_separator(true).build()
}

impl fmt::Display for FailOn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FailOn::Error => "error",
            FailOn::Warning => "warning",
            FailOn::Note => "note",
            FailOn::Never => "never",
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rules::{PremiseStatus, RuleMeta};

    pub(crate) struct Dummy(pub &'static RuleMeta);
    impl Rule for Dummy {
        fn meta(&self) -> &'static RuleMeta {
            self.0
        }
    }
    pub(crate) static META: RuleMeta = RuleMeta {
        code: "G3999",
        slug: "test-rule",
        title: "Test rule",
        status: PremiseStatus::Enforced,
        severity: Severity::Error,
        confidence: Confidence::High,
        change: crate::rules::change::SHA256,
        explain: "test",
        fixes: &[],
        premise: crate::rules::Premise::NotApplicable("test rule"),
        examples: &[],
    };
    static DUMMY: Dummy = Dummy(&META);

    fn policy(toml: &str) -> Result<(Policy, Vec<String>), Error> {
        Policy::from_config(&Config::parse(toml, "t.toml")?, "t.toml", &[&DUMMY])
    }

    #[test]
    fn full_config_parses() {
        let (p, w) = policy(
            r#"
min_git_version = "2.28"
fail_on = "warning"
min_confidence = "low"
[rules]
G3999 = { severity = "note" }
[[ignore]]
rules = ["test-rule"]
paths = ["legacy/**", "*.bats"]
reason = "old"
"#,
        )
        .unwrap();
        assert!(w.is_empty());
        assert_eq!(p.min_git, GitVersion::new(2, 28, 0));
        assert_eq!(p.fail_on, FailOn::Warning);
        assert_eq!(p.min_confidence, Confidence::Low);
        assert_eq!(p.severity("G3999", Severity::Error), Severity::Note);
        assert!(!p.is_off("G3999"));
        assert!(p.path_ignore("G3999", "legacy/a/b.sh").is_some());
        assert!(p.path_ignore("G3999", "t/deep/x.bats").is_some());
        assert!(p.path_ignore("G3999", "src/legacy/b.sh").is_none());
        assert!(p.path_ignore("G3101", "legacy/b.sh").is_none());
    }

    #[test]
    fn unknown_keys_are_errors() {
        let e = policy("fail-on = \"error\"\n").unwrap_err();
        assert!(e.to_string().contains("t.toml"), "{e}");
        assert!(e.to_string().contains("fail-on"), "{e}");
        assert!(policy("[rules]\nG3999 = { sev = \"note\" }\n").is_err());
        assert!(policy("[[ignore]]\npaths = [\"a\"]\nwhy = \"x\"\n").is_err());
        assert!(policy("fail_on = \"sometimes\"\n").is_err());
        assert!(policy("min_git_version = \"two\"\n").is_err());
        assert!(policy("[[ignore]]\npaths = []\n").is_err());
    }

    #[test]
    fn off_and_unknown_rules() {
        let (p, w) = policy("[rules]\nG3999 = \"off\"\nG1234 = \"off\"\n").unwrap();
        assert!(p.is_off("G3999"));
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("G1234"));
        // An entry naming only unknown rules does not become "all rules".
        let (p, _) = policy("[[ignore]]\nrules = [\"G1234\"]\npaths = [\"**\"]\n").unwrap();
        assert!(p.path_ignore("G3999", "a.sh").is_none());
        let (p, _) = policy("[[ignore]]\npaths = [\"vendor/\"]\n").unwrap();
        assert!(p.path_ignore("G3999", "vendor/x/y.sh").is_some());
    }

    #[test]
    fn unused_ignores_name_the_line_and_the_part() {
        let toml = "# c\n\n[[ignore]]\npaths = [\"a/\", \"b/\"]\n\n[[ignore]]\nrules = [\"G3999\"]\npaths = [\"c.sh\"]\n";
        let (p, _) = policy(toml).unwrap();
        let mut used = IgnoreUse::new();
        let all = p.unused_ignores(&used, &[]);
        assert_eq!(
            all,
            [
                "line 3: this [[ignore]] entry matches no finding (every rule in `a/`, `b/`)",
                "line 6: this [[ignore]] entry matches no finding (G3999 in `c.sh`)",
            ]
        );
        assert_eq!(p.unused_ignores(&used, &["b/x.sh"]), all[1..]);
        p.mark_ignores("G3999", "a/x.sh", &mut used);
        p.mark_ignores("G3101", "c.sh", &mut used);
        assert_eq!(
            p.unused_ignores(&used, &[])[0],
            "line 3: paths of this [[ignore]] entry that match no finding: `b/`"
        );
        p.mark_ignores("G3999", "c.sh", &mut used);
        assert_eq!(p.unused_ignores(&used, &[]).len(), 1);
        // The rule did not run: nobody knows.
        let (p, _) = policy(&format!("[rules]\nG3999 = \"off\"\n{toml}")).unwrap();
        assert_eq!(p.unused_ignores(&IgnoreUse::new(), &[]).len(), 1);
    }

    #[test]
    fn fail_on_threshold() {
        assert!(FailOn::Error.fails(Severity::Error));
        assert!(!FailOn::Error.fails(Severity::Warning));
        assert!(FailOn::Warning.fails(Severity::Warning));
        assert!(FailOn::Note.fails(Severity::Note));
        assert!(!FailOn::Never.fails(Severity::Error));
    }
}
