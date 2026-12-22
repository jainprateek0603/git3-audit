//! Report sinks: human, json, sarif (now); github, gitlab and step summary later.
//! Findings go to the sink; diagnostics go to stderr.

use std::path::PathBuf;
use std::str::FromStr;

pub mod human;
pub mod json;
pub mod sarif;

/// Output format of one sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Human,
    Json,
    Sarif,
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
            "github" | "gitlab" => {
                return Err(format!("report format {fmt:?} is not implemented yet"));
            }
            _ => {
                return Err(format!(
                    "unknown report format {fmt:?} (human, json, sarif)"
                ));
            }
        };
        Ok(Sink { format, path })
    }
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
        assert!(
            "github"
                .parse::<Sink>()
                .unwrap_err()
                .contains("not implemented")
        );
    }
}
