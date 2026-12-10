//! Git versions and the feature floor table used to pick version-aware fixes (arch §6.5).

use std::fmt;
use std::str::FromStr;

/// A Git release version, `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GitVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl GitVersion {
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

/// Default `--min-git`: Git 2.25 (Ubuntu 20.04).
pub const DEFAULT_MIN_GIT: GitVersion = GitVersion::new(2, 25, 0);

impl fmt::Display for GitVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Error parsing a [`GitVersion`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid Git version: {0:?}")]
pub struct ParseVersionError(String);

impl FromStr for GitVersion {
    type Err = ParseVersionError;

    /// Accepts `2.45`, `2.45.1`, `v2.45.1`, `2.45.1.windows.1`, `2.98.0-rc1`
    /// and `git version 2.45.1`. Suffixes after the third number are ignored.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseVersionError(s.to_owned());
        let t = s.trim();
        let t = t.strip_prefix("git version ").unwrap_or(t);
        let t = t.strip_prefix('v').unwrap_or(t);
        let mut nums = [0u16; 3];
        let mut parts = t.split('.');
        for (i, slot) in nums.iter_mut().enumerate() {
            let Some(part) = parts.next() else {
                if i >= 2 {
                    break;
                }
                return Err(err());
            };
            let digits: &str = &part[..part
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(part.len())];
            if digits.is_empty() || (digits.len() != part.len() && i < 2) {
                return Err(err());
            }
            *slot = digits.parse().map_err(|_| err())?;
            if digits.len() != part.len() {
                break;
            }
        }
        Ok(Self::new(nums[0], nums[1], nums[2]))
    }
}

/// A Git feature whose availability depends on the Git version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    /// `git replace --convert-graft-file`
    ReplaceConvertGraftFile,
    /// `git branch --show-current`
    BranchShowCurrent,
    /// `git rev-parse --show-object-format`
    RevParseShowObjectFormat,
    /// `git init --object-format`
    InitObjectFormat,
    /// `git init -b` / `--initial-branch`
    InitInitialBranch,
    /// `init.defaultBranch` config
    InitDefaultBranchConfig,
    /// `GIT_CONFIG_COUNT` environment
    GitConfigCount,
    /// `GIT_CONFIG_SYSTEM` environment
    GitConfigSystem,
    /// `git name-rev --annotate-stdin`
    NameRevAnnotateStdin,
    /// `safe.bareRepository` config
    SafeBareRepository,
    /// `git pack-redundant` dies without `--i-still-use-this`
    PackRedundantNeedsFlag,
    /// `git init --ref-format`
    InitRefFormat,
    /// `git rev-parse --show-ref-format`
    RevParseShowRefFormat,
    /// `GIT_DEFAULT_REF_FORMAT` environment (value `files` only)
    GitDefaultRefFormatEnv,
    /// reftable backend (`--ref-format=reftable`)
    ReftableBackend,
    /// `init.defaultObjectFormat` config
    InitDefaultObjectFormatConfig,
    /// `init.defaultRefFormat` config
    InitDefaultRefFormatConfig,
    /// `git whatchanged` dies without `--i-still-use-this`
    WhatchangedNeedsFlag,
    /// `git ls-remote --show-object-format`
    LsRemoteShowObjectFormat,
    /// `--ref-storage-format`
    RefStorageFormatFlag,
    /// `init.defaultRefStorageFormat` config
    InitDefaultRefStorageFormatConfig,
    /// `GIT_DEFAULT_REF_STORAGE_FORMAT` environment
    GitDefaultRefStorageFormatEnv,
}

impl Feature {
    /// Every feature, in table order.
    pub const ALL: [Feature; 22] = [
        Feature::ReplaceConvertGraftFile,
        Feature::BranchShowCurrent,
        Feature::RevParseShowObjectFormat,
        Feature::InitObjectFormat,
        Feature::InitInitialBranch,
        Feature::InitDefaultBranchConfig,
        Feature::GitConfigCount,
        Feature::GitConfigSystem,
        Feature::NameRevAnnotateStdin,
        Feature::SafeBareRepository,
        Feature::PackRedundantNeedsFlag,
        Feature::InitRefFormat,
        Feature::RevParseShowRefFormat,
        Feature::GitDefaultRefFormatEnv,
        Feature::ReftableBackend,
        Feature::InitDefaultObjectFormatConfig,
        Feature::InitDefaultRefFormatConfig,
        Feature::WhatchangedNeedsFlag,
        Feature::LsRemoteShowObjectFormat,
        Feature::RefStorageFormatFlag,
        Feature::InitDefaultRefStorageFormatConfig,
        Feature::GitDefaultRefStorageFormatEnv,
    ];

    /// First Git release that has this feature.
    pub fn min_git(self) -> GitVersion {
        FEATURE_MIN_VERSION
            .iter()
            .find(|(f, _)| *f == self)
            .map(|(_, v)| *v)
            .expect("every feature is in FEATURE_MIN_VERSION")
    }

    /// Whether `git` has this feature.
    pub fn available_in(self, git: GitVersion) -> bool {
        git >= self.min_git()
    }
}

const fn v(minor: u16) -> GitVersion {
    GitVersion::new(2, minor, 0)
}

/// First release tag whose source contains each feature
/// (checked against `git/git` tags on 2026-12-08). Sorted by version.
pub const FEATURE_MIN_VERSION: &[(Feature, GitVersion)] = &[
    (Feature::ReplaceConvertGraftFile, v(18)),
    (Feature::BranchShowCurrent, v(22)),
    (Feature::RevParseShowObjectFormat, v(25)),
    (Feature::InitObjectFormat, v(27)),
    (Feature::InitInitialBranch, v(28)),
    (Feature::InitDefaultBranchConfig, v(28)),
    (Feature::GitConfigCount, v(31)),
    (Feature::GitConfigSystem, v(32)),
    (Feature::NameRevAnnotateStdin, v(36)),
    (Feature::SafeBareRepository, v(38)),
    (Feature::PackRedundantNeedsFlag, v(41)),
    (Feature::InitRefFormat, v(44)),
    (Feature::RevParseShowRefFormat, v(44)),
    (Feature::GitDefaultRefFormatEnv, v(44)),
    (Feature::ReftableBackend, v(45)),
    (Feature::InitDefaultObjectFormatConfig, v(47)),
    (Feature::InitDefaultRefFormatConfig, v(47)),
    (Feature::WhatchangedNeedsFlag, v(51)),
    (Feature::LsRemoteShowObjectFormat, v(98)),
    (Feature::RefStorageFormatFlag, v(98)),
    (Feature::InitDefaultRefStorageFormatConfig, v(98)),
    (Feature::GitDefaultRefStorageFormatEnv, v(98)),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> GitVersion {
        s.parse().unwrap()
    }

    #[test]
    fn parses_common_forms() {
        assert_eq!(p("2.45"), GitVersion::new(2, 45, 0));
        assert_eq!(p("2.45.1"), GitVersion::new(2, 45, 1));
        assert_eq!(p("v2.45.1"), GitVersion::new(2, 45, 1));
        assert_eq!(p("git version 2.55.0.windows.1"), GitVersion::new(2, 55, 0));
        assert_eq!(p("2.98.0-rc1"), GitVersion::new(2, 98, 0));
        assert_eq!(p(" 2.25.1\n"), GitVersion::new(2, 25, 1));
    }

    #[test]
    fn rejects_garbage() {
        for s in [
            "",
            "2",
            "x.y",
            "2.x",
            "2.45a",
            "git version",
            "2..1",
            "99999.1",
        ] {
            assert!(s.parse::<GitVersion>().is_err(), "{s:?} should fail");
        }
    }

    #[test]
    fn display_round_trips() {
        let v = GitVersion::new(2, 47, 3);
        assert_eq!(v.to_string(), "2.47.3");
        assert_eq!(p(&v.to_string()), v);
    }

    #[test]
    fn ordering_is_numeric() {
        assert!(p("2.9") < p("2.10"));
        assert!(p("2.45.1") > p("2.45"));
        assert!(p("3.0") > p("2.98"));
    }

    #[test]
    fn table_is_complete_and_unique() {
        assert_eq!(FEATURE_MIN_VERSION.len(), Feature::ALL.len());
        for f in Feature::ALL {
            let n = FEATURE_MIN_VERSION.iter().filter(|(g, _)| *g == f).count();
            assert_eq!(n, 1, "{f:?} appears {n} times");
        }
    }

    #[test]
    fn table_is_sorted_and_in_all_order() {
        assert!(FEATURE_MIN_VERSION.windows(2).all(|w| w[0].1 <= w[1].1));
        let order: Vec<_> = FEATURE_MIN_VERSION.iter().map(|(f, _)| *f).collect();
        assert_eq!(order, Feature::ALL);
    }

    #[test]
    fn table_matches_architecture_doc() {
        use Feature::*;
        let expect = [
            (ReplaceConvertGraftFile, "2.18"),
            (BranchShowCurrent, "2.22"),
            (RevParseShowObjectFormat, "2.25"),
            (InitObjectFormat, "2.27"),
            (InitInitialBranch, "2.28"),
            (InitDefaultBranchConfig, "2.28"),
            (GitConfigCount, "2.31"),
            (GitConfigSystem, "2.32"),
            (NameRevAnnotateStdin, "2.36"),
            (SafeBareRepository, "2.38"),
            (PackRedundantNeedsFlag, "2.41"),
            (InitRefFormat, "2.44"),
            (RevParseShowRefFormat, "2.44"),
            (GitDefaultRefFormatEnv, "2.44"),
            (ReftableBackend, "2.45"),
            (InitDefaultObjectFormatConfig, "2.47"),
            (InitDefaultRefFormatConfig, "2.47"),
            (WhatchangedNeedsFlag, "2.51"),
            (LsRemoteShowObjectFormat, "2.98"),
            (RefStorageFormatFlag, "2.98"),
            (InitDefaultRefStorageFormatConfig, "2.98"),
            (GitDefaultRefStorageFormatEnv, "2.98"),
        ];
        for (f, ver) in expect {
            assert_eq!(f.min_git(), p(ver), "{f:?}");
        }
    }

    #[test]
    fn availability_against_default_min_git() {
        assert_eq!(DEFAULT_MIN_GIT, p("2.25"));
        assert!(Feature::RevParseShowObjectFormat.available_in(DEFAULT_MIN_GIT));
        assert!(!Feature::InitObjectFormat.available_in(DEFAULT_MIN_GIT));
        assert!(Feature::InitObjectFormat.available_in(p("2.27.0")));
        assert!(!Feature::LsRemoteShowObjectFormat.available_in(p("2.97.9")));
    }
}
