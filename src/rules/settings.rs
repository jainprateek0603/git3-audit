//! Git settings made anywhere in a unit, for config rules (G3406, G3407,
//! aliases): gitconfig files, `git config key value`, `git -c key=value` and
//! `GIT_CONFIG_KEY_n`/`GIT_CONFIG_VALUE_n` pairs.

use std::collections::HashMap;

use super::{At, UnitCtx};
use crate::analyze::{Event, Word, norm_key};
use crate::extract::Lang;

pub(super) struct Setting {
    /// Normalised: section and name lower-case.
    pub key: String,
    pub value: String,
    pub at: At,
    pub minus: u8,
    /// From a gitconfig file (its `!` aliases are analysed as shell units).
    pub from_file: bool,
}

/// Settings with a static key and value.
pub(super) fn settings(u: &UnitCtx<'_>) -> Vec<Setting> {
    let mut out = Vec::new();
    let mut env_keys: HashMap<String, String> = HashMap::new();
    for (region, (reg, facts)) in u.unit.regions.iter().zip(&u.facts.regions).enumerate() {
        if reg.lang == Lang::GitConfig {
            gitconfig(&reg.text, region, &mut out);
            continue;
        }
        let mut calls = facts.git_calls.iter().peekable();
        for (i, c) in facts.commands.iter().enumerate() {
            let call = calls.next_if(|g| g.command == i);
            let minus = u8::from(c.degraded) + u8::from(call.is_some_and(|g| g.dynamic_exe));
            let mut add = |key: &str, value: &str, w: &Word| {
                out.push(Setting {
                    key: norm_key(key),
                    value: value.to_string(),
                    at: At::Region {
                        region,
                        span: w.span.clone(),
                    },
                    minus,
                    from_file: false,
                });
            };
            for p in call.iter().flat_map(|g| &g.globals.config) {
                if let (Some(k), Some(v)) = (&p.key, &p.value) {
                    add(k, v, &p.word);
                }
            }
            // `env A=b git` prefixes are only in the git call
            for (k, w) in call.map_or(&c.env, |g| &g.env) {
                let Some(v) = w.text.as_deref() else { continue };
                if let Some(n) = k.strip_prefix("GIT_CONFIG_KEY_") {
                    env_keys.insert(n.to_string(), v.to_string());
                } else if let Some(key) = k
                    .strip_prefix("GIT_CONFIG_VALUE_")
                    .and_then(|n| env_keys.get(n))
                {
                    add(key, v, w);
                }
            }
        }
    }
    for e in &u.facts.events {
        if let Event::ConfigSet {
            key: Some(key),
            value: Some(value),
            ..
        } = &e.event
        {
            let facts = &u.facts.regions[e.region];
            let call = facts.git_calls.iter().find(|g| g.span == e.span);
            out.push(Setting {
                key: key.clone(),
                value: value.clone(),
                at: At::Region {
                    region: e.region,
                    span: e.span.clone(),
                },
                // the event's own flag also counts the region, which the
                // engine subtracts itself
                minus: call.map_or(0, |g| {
                    u8::from(facts.commands[g.command].degraded) + u8::from(g.dynamic_exe)
                }),
                from_file: false,
            });
        }
    }
    out
}

/// `key = value` lines of a gitconfig file.
fn gitconfig(text: &str, region: usize, out: &mut Vec<Setting>) {
    let mut section = String::new();
    let mut offset = 0;
    for piece in text.split_inclusive('\n') {
        let mut line = piece.trim();
        let mut start = offset + (piece.len() - piece.trim_start().len());
        offset += piece.len();
        if line.starts_with('[') {
            let Some(close) = line.find(']') else {
                continue;
            };
            section = match line[1..close].split_once('"') {
                Some((s, sub)) => format!("{}.{}", s.trim(), sub.trim_end_matches('"')),
                None => line[1..close].trim().to_string(),
            };
            // `[core] commentChar = auto` is allowed
            let rest = line[close + 1..].trim_start();
            start += line.len() - rest.len();
            line = rest;
        }
        if line.is_empty() || line.starts_with(['#', ';']) || section.is_empty() {
            continue;
        }
        let (name, value) = match line.split_once('=') {
            Some((n, v)) => (n.trim(), config_value(v)),
            None => (line, "true".to_string()),
        };
        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            continue;
        }
        out.push(Setting {
            key: norm_key(&format!("{section}.{name}")),
            value,
            at: At::Region {
                region,
                span: start..start + line.len(),
            },
            minus: 0,
            from_file: true,
        });
    }
}

/// Value after `=`: quotes removed, inline comment cut.
fn config_value(v: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut it = v.trim().chars();
    while let Some(c) = it.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => out.extend(it.next()),
            '#' | ';' if !quoted => break,
            _ => out.push(c),
        }
    }
    out.trim_end().to_string()
}

/// Git's boolean `true` spellings.
pub(super) fn is_true(v: &str) -> bool {
    ["true", "yes", "on"]
        .iter()
        .any(|t| v.eq_ignore_ascii_case(t))
        || v.parse::<i64>().is_ok_and(|n| n != 0)
}

/// Words of the git command an alias runs (`["log", "-1"]`), if it is one.
/// `!cmd` aliases: the words after the first `git`.
pub(super) fn alias_command(value: &str) -> Vec<&str> {
    let (shell, body) = match value.strip_prefix('!') {
        Some(b) => (true, b),
        None => (false, value),
    };
    let mut words = body
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .peekable();
    if shell && !words.any(|w| w == "git") {
        return Vec::new();
    }
    // leading global options
    while let Some(o) = words.next_if(|w| w.starts_with('-')) {
        if matches!(o, "-c" | "-C") {
            words.next();
        }
    }
    words.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitconfig_entries() {
        let text = "[core] commentChar = auto\n\tpreferSymlinkRefs\n# x = y\n[Alias]\n wc = \"whatchanged -p\" ; c\n[remote \"Up\"]\n\tURL = a#b\n";
        let mut v = Vec::new();
        gitconfig(text, 0, &mut v);
        let got: Vec<_> = v
            .iter()
            .map(|s| {
                let At::Region { span, .. } = &s.at else {
                    unreachable!()
                };
                (s.key.as_str(), s.value.as_str(), &text[span.clone()])
            })
            .collect();
        assert_eq!(
            got,
            [
                ("core.commentchar", "auto", "commentChar = auto"),
                ("core.prefersymlinkrefs", "true", "preferSymlinkRefs"),
                ("alias.wc", "whatchanged -p", "wc = \"whatchanged -p\" ; c"),
                ("remote.Up.url", "a", "URL = a#b"),
            ]
        );
    }

    #[test]
    fn booleans_and_aliases() {
        assert!(is_true("Yes") && is_true("1") && !is_true("0") && !is_true("off"));
        assert_eq!(alias_command("-c a=b log -1"), ["log", "-1"]);
        assert_eq!(alias_command("!cd x && git --no-pager log"), ["log"]);
        assert!(alias_command("!echo log").is_empty());
    }
}
