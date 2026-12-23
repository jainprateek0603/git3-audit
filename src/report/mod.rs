//! Report sinks: human, json, sarif, github with step summary, gitlab.
//! Findings go to the sink; diagnostics go to stderr.

use std::path::PathBuf;
use std::str::FromStr;

use crate::rules::{Finding, Severity};

pub mod github;
pub mod gitlab;
pub mod human;
pub mod json;
pub mod markdown;
pub mod sarif;
pub mod text;

/// Output format of one sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Human,
    Json,
    Sarif,
    Github,
    Gitlab,
}

/// `--report <fmt>[=<path>]`: format and destination (stdout when `None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sink {
    pub format: Format,
    pub path: Option<PathBuf>,
}

impl FromStr for Sink {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (fmt, path) = match s.split_once('=') {
            Some((f, p)) if !p.is_empty() => (f, Some(PathBuf::from(p))),
            Some(_) => return Err(format!("missing path after `=` in {s:?}")),
            None => (s, None),
        };
        let format = match fmt {
            "human" => Format::Human,
            "json" => Format::Json,
            "sarif" => Format::Sarif,
            "github" => Format::Github,
            "gitlab" => Format::Gitlab,
            _ => {
                return Err(format!(
                    "unknown report format {fmt:?} (human, json, sarif, github, gitlab)"
                ));
            }
        };
        Ok(Sink { format, path })
    }
}

/// `2 errors, 1 note`: findings per severity, without zeros.
fn by_severity<'a>(findings: impl Iterator<Item = &'a Finding> + Clone) -> String {
    join(
        [Severity::Error, Severity::Warning, Severity::Note]
            .into_iter()
            .filter_map(|s| {
                let n = findings.clone().filter(|f| f.severity == s).count();
                let plural = if n == 1 { "" } else { "s" };
                (n > 0).then(|| format!("{n} {s}{plural}"))
            }),
    )
}

fn join(it: impl Iterator<Item = String>) -> String {
    it.collect::<Vec<_>>().join(", ")
}

/// `s` with a full stop, unless it ends a sentence already.
fn sentence(s: &str) -> String {
    let s = s.trim_end();
    if s.ends_with(['.', '!', '?']) {
        s.to_string()
    } else {
        format!("{s}.")
    }
}

/// At most `max` UTF-16 units, with `…` where it was cut.
fn clip(s: &str, max: usize) -> String {
    if s.encode_utf16().count() <= max {
        return s.to_string();
    }
    let mut left = max - 1;
    let mut out: String = s
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sinks() {
        assert_eq!(
            "json=out/r.json".parse::<Sink>().unwrap(),
            Sink {
                format: Format::Json,
                path: Some("out/r.json".into())
            }
        );
        assert_eq!("human".parse::<Sink>().unwrap().path, None);
        assert!("json=".parse::<Sink>().is_err());
        assert!("xml".parse::<Sink>().is_err());
        assert_eq!("gitlab".parse::<Sink>().unwrap().format, Format::Gitlab);
    }
}
