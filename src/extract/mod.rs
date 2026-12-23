//! Extraction: `FileKind` → execution units made of regions, each with a
//! span map back to the file (arch §6.2).
//!
//! A **unit** is the scope where "same filesystem, same shell session, in
//! order" holds (a shell script, a CI job, a Dockerfile stage). Sequence rules
//! (G3301, G3701, G3702) only connect events inside one unit.

use std::ops::Range;

use crate::classify::{CodeLang, FileKind};
use crate::source::Source;

mod dockerfile;
mod gitconfig;
mod makefile;
mod yaml;
mod yaml_map;

pub(crate) use makefile::define_bodies as makefile_defines;

/// Interpreter name (`bash`, `/usr/bin/pwsh`, `cmd.exe /c`) → language.
fn yaml_shell_lang(value: &str) -> Lang {
    yaml::shell_lang(value)
}

/// Language of a region's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    /// POSIX sh / bash (zsh is parsed as bash with `degraded`).
    Sh,
    Pwsh,
    Cmd,
    /// A gitconfig file: config rules read it directly.
    GitConfig,
    /// Source code: literal rules and (later) string extraction.
    Code(CodeLang),
    /// A shell we do not analyse (`shell: python`, custom interpreters).
    Other,
}

/// A piece of analysable text and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub lang: Lang,
    /// Text handed to the analyzer. Normalisation is length-preserving.
    pub text: String,
    pub map: SpanMap,
    /// Where in the file's structure (e.g. `jobs.build.steps[1].run`).
    pub origin: String,
    /// Spans are approximate (confidence −1).
    pub approx: bool,
    /// Extracted by a fallback path (e.g. YAML the parser rejected) or with a
    /// dialect we only approximate (zsh): confidence −1.
    pub degraded: bool,
    /// Starts a fresh shell (cwd and env reset). `false` when it continues the
    /// previous region's session (GitLab `before_script` + `script`).
    pub new_session: bool,
}

/// A sequence of regions that share one shell session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub regions: Vec<Region>,
}

/// Something worth telling the user that is not a finding.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Diag {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub units: Vec<Unit>,
    pub diags: Vec<Diag>,
}

impl Extracted {
    pub fn regions(&self) -> impl Iterator<Item = &Region> {
        self.units.iter().flat_map(|u| u.regions.iter())
    }
}

/// A value in a YAML file, for rules about keys.
pub(crate) struct YamlValue {
    /// `["jobs", "build", "steps", "[1]", "uses"]`
    pub path: Vec<String>,
    pub value: String,
    pub span: Range<usize>,
}

/// Every value of a YAML file; none if it cannot be parsed.
pub(crate) fn yaml_values(src: &str) -> Vec<YamlValue> {
    let scalars = yaml::scalars(src).unwrap_or_default();
    let value = |s: yaml::Scalar| YamlValue {
        path: s.path,
        value: s.value,
        span: s.span,
    };
    scalars.into_iter().map(value).collect()
}

/// Split a classified file into units and regions.
pub fn extract(kind: FileKind, src: &Source) -> Extracted {
    let whole = |lang, degraded| Extracted {
        units: vec![Unit {
            name: "file".into(),
            regions: vec![Region {
                lang,
                text: src.text.clone(),
                map: SpanMap::identity(0),
                origin: String::new(),
                approx: false,
                degraded,
                new_session: true,
            }],
        }],
        diags: Vec::new(),
    };
    match kind {
        FileKind::Shell { zsh } => whole(Lang::Sh, zsh),
        FileKind::Pwsh => whole(Lang::Pwsh, false),
        FileKind::Cmd => whole(Lang::Cmd, false),
        FileKind::Code(l) => whole(Lang::Code(l), false),
        FileKind::GitConfig => gitconfig::extract(&src.text),
        FileKind::Dockerfile => dockerfile::extract(&src.text),
        FileKind::GhaWorkflow
        | FileKind::GhaAction
        | FileKind::GitlabCi
        | FileKind::CiYaml(_)
        | FileKind::GenericYaml => yaml::extract(kind, &src.text),
        FileKind::Makefile => makefile::extract(&src.text),
        // Only with --include-docs (later).
        FileKind::Docs => Extracted::default(),
    }
}

// ---------------------------------------------------------------- SpanMap

/// One mapped piece: region bytes `reg` came from file bytes `file`.
/// `direct`: byte-for-byte equal. Otherwise an escape (`''`, `\t`) whose
/// region text stands for the whole file range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seg {
    pub reg: Range<usize>,
    pub file: Range<usize>,
    pub direct: bool,
}

/// Region offsets → file offsets (piecewise linear).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanMap {
    /// Region byte `i` is file byte `offset + i`.
    Identity { offset: usize },
    /// Ordered segments. Region bytes between segments are fold separators
    /// (a space or newline YAML inserted) and map to the previous segment's end.
    Segments(Vec<Seg>),
    /// Everything maps to one file offset (approximate).
    Point(usize),
}

impl SpanMap {
    pub fn identity(offset: usize) -> SpanMap {
        SpanMap::Identity { offset }
    }

    /// File offset of region offset `r`.
    pub fn to_file(&self, r: usize) -> usize {
        match self {
            SpanMap::Identity { offset } => offset + r,
            SpanMap::Point(p) => *p,
            SpanMap::Segments(segs) => {
                // last segment starting at or before r
                let i = segs.partition_point(|s| s.reg.start <= r);
                if i == 0 {
                    return segs.first().map_or(0, |s| s.file.start);
                }
                let s = &segs[i - 1];
                if r < s.reg.end {
                    if s.direct {
                        s.file.start + (r - s.reg.start)
                    } else {
                        s.file.start
                    }
                } else {
                    s.file.end // separator after this segment
                }
            }
        }
    }

    /// File range of region range `r`.
    pub fn to_file_range(&self, r: Range<usize>) -> Range<usize> {
        let start = self.to_file(r.start);
        if r.is_empty() {
            return start..start;
        }
        let end = match self {
            SpanMap::Segments(segs) => {
                // end of the segment holding the last byte
                let last = r.end - 1;
                let i = segs.partition_point(|s| s.reg.start <= last);
                match i.checked_sub(1).map(|i| &segs[i]) {
                    Some(s) if last < s.reg.end && s.direct => {
                        s.file.start + (last - s.reg.start) + 1
                    }
                    Some(s) => s.file.end,
                    None => start,
                }
            }
            _ => self.to_file(r.end - 1) + 1,
        };
        start..end.max(start)
    }
}

/// GitHub Actions `${{ … }}` → a same-length identifier, so tree-sitter-bash
/// does not see syntax errors. Newlines inside are kept (line structure).
pub fn normalize_gha_expressions(text: &str) -> String {
    let mut out = text.as_bytes().to_vec();
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(off) = text[i..].find("${{") {
        let start = i + off;
        let Some(close) = text[start + 3..].find("}}") else {
            break;
        };
        let end = start + 3 + close + 2;
        const TAG: &[u8] = b"_GHAEXPR";
        for (k, j) in (start..end).enumerate() {
            if b[j] != b'\n' && b[j] != b'\r' {
                out[j] = if k < TAG.len() { TAG[k] } else { b'_' };
            }
        }
        i = end;
    }
    // Only ASCII bytes replaced whole multibyte chars' bytes, so this is UTF-8.
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_point_maps() {
        let m = SpanMap::identity(10);
        assert_eq!(m.to_file(3), 13);
        assert_eq!(m.to_file_range(2..5), 12..15);
        let p = SpanMap::Point(7);
        assert_eq!(p.to_file_range(0..9), 7..8);
    }

    #[test]
    fn segment_map_with_separators_and_escapes() {
        // region "ab cd'": "ab" from 10..12, sep " ", "cd" from 20..22, "'" from escape 22..24
        let m = SpanMap::Segments(vec![
            Seg {
                reg: 0..2,
                file: 10..12,
                direct: true,
            },
            Seg {
                reg: 3..5,
                file: 20..22,
                direct: true,
            },
            Seg {
                reg: 5..6,
                file: 22..24,
                direct: false,
            },
        ]);
        assert_eq!(m.to_file(1), 11);
        assert_eq!(m.to_file(2), 12, "separator maps to previous end");
        assert_eq!(m.to_file(4), 21);
        assert_eq!(m.to_file(5), 22);
        assert_eq!(m.to_file_range(3..5), 20..22);
        assert_eq!(m.to_file_range(0..6), 10..24);
    }

    #[test]
    fn gha_expressions_keep_length() {
        let t = "git fetch origin \"${{ github.sha }}\" && echo ${{ x }}é";
        let n = normalize_gha_expressions(t);
        assert_eq!(n.len(), t.len());
        assert!(!n.contains("${{"));
        assert!(n.contains("\"_GHAEXPR"));
        assert_eq!(&n[..17], "git fetch origin ");
        assert!(n.ends_with('é'));
    }
}
