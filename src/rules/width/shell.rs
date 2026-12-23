//! The width rules in shell: parameter expansions, and commands that cut
//! or hash the output of Git.

use std::ops::Range;

use super::code::{aware, is_header, line_start};
use super::names::{Oid, oid_name};
use super::{Found, near};
use crate::analyze::{CommandCall, Facts, GitCall, program};

fn push(out: &mut Vec<Found>, text: &str, range: Range<usize>, oid: Oid) {
    out.push(Found {
        text: text[range.clone()].to_string(),
        weak: oid == Oid::Weak,
        range,
    });
}

fn name_len(t: &str) -> usize {
    t.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(t.len())
}

fn number_ends(rest: &str) -> bool {
    !rest.starts_with(|c: char| c.is_ascii_alphanumeric())
}

/// `[ ${#sha} -eq 40 ]`, `(( ${#sha} != 40 ))`. `parts`: text outside
/// comments.
pub(super) fn lengths(text: &str, parts: &[Range<usize>], out: &mut Vec<Found>) {
    for part in parts {
        let t = &text[part.clone()];
        for (at, _) in t.match_indices("${#") {
            let var = &t[at + 3..];
            let n = name_len(var);
            let Some(rest) = var[n..].strip_prefix('}') else {
                continue;
            };
            let rest = rest.trim_start_matches('"').trim_start();
            let ops = ["-eq", "-ne", "-gt", "-le", "==", "!=", "<=", "=", ">"];
            let value = ops
                .iter()
                .find_map(|op| rest.strip_prefix(op))
                .map(|r| r.trim_start().trim_start_matches(['"', '\'']));
            let Some(after) = value.and_then(|v| v.strip_prefix("40")) else {
                continue;
            };
            let range = part.start + at..part.end - after.len();
            if let Some(oid) = oid_name(&var[..n]).filter(|_| number_ends(after))
                && !aware(text, range.clone())
            {
                push(out, text, range, oid);
            }
        }
    }
}

/// `${sha:0:40}`, `${sha:2:38}`, `git ls-remote | cut -c1-40`.
pub(super) fn slices(text: &str, parts: &[Range<usize>], facts: &Facts, out: &mut Vec<Found>) {
    for part in parts {
        let t = &text[part.clone()];
        for (at, _) in t.match_indices("${") {
            let var = &t[at + 2..];
            let n = name_len(var);
            let Some((range, _)) = var[n..].split_once('}') else {
                continue;
            };
            let range: String = range.split_whitespace().collect();
            let loose = range == ":2:38";
            if !(loose || matches!(range.as_str(), ":0:40" | "::40")) {
                continue;
            }
            let end = at + 2 + var.find('}').unwrap_or(n) + 1;
            let oid = oid_name(&var[..n])
                .or_else(|| (loose && t.contains("objects/")).then_some(Oid::Strong));
            let range = part.start + at..part.start + end;
            if let Some(oid) = oid
                && !aware(text, range.clone())
            {
                push(out, text, range, oid);
            }
        }
    }
    for (i, c) in facts.commands.iter().enumerate() {
        if cuts(c)
            && let Some(oid) = input(text, facts, i)
            && !aware(text, c.span.clone())
        {
            push(out, text, c.span.clone(), oid);
        }
    }
}

/// `cut -c1-40`, `head -c 40`, `awk '{print substr($1, 1, 40)}'`.
fn cuts(c: &CommandCall) -> bool {
    let Some((name, args)) = program(c) else {
        return false;
    };
    let args: Vec<&str> = args.iter().filter_map(|w| w.text.as_deref()).collect();
    let joined = args.join(" ");
    let value = |flags: &[&str]| {
        flags.iter().find_map(|f| {
            let i = args.iter().position(|a| a.starts_with(f))?;
            let rest = args[i][f.len()..].trim_start_matches('=');
            Some(if rest.is_empty() {
                args.get(i + 1).copied().unwrap_or("")
            } else {
                rest
            })
        })
    };
    match name {
        "cut" => matches!(
            value(&["-c", "-b", "--characters", "--bytes"]),
            Some("1-40" | "-40" | "3-40")
        ),
        "head" => value(&["-c", "--bytes"]) == Some("40"),
        "awk" | "gawk" | "mawk" => {
            let t: String = joined.split_whitespace().collect();
            t.contains("substr($1,1,40)") || t.contains("substr($0,1,40)")
        }
        _ => false,
    }
}

/// Filters that leave the ID at the start of the line.
const FILTERS: &[&str] = &[
    "grep", "egrep", "fgrep", "tail", "head", "sort", "uniq", "tee",
];

/// What command `i` reads starts with an object ID: a pipe from Git or from
/// `echo "$sha"`, or `<<< "$sha"`.
fn input(text: &str, facts: &Facts, i: usize) -> Option<Oid> {
    let c = &facts.commands[i];
    let line = text[c.span.end..].lines().next().unwrap_or("");
    let own = text[c.span.clone()].split_once("<<<").map(|(_, w)| w);
    if let Some(word) = own.or_else(|| line.trim_start().strip_prefix("<<<")) {
        return variable(word.split(['|', ';', ')']).next().unwrap_or(""));
    }
    let mut right = i;
    for _ in 0..4 {
        let start = facts.commands[right].span.start;
        // the last command that ends before this one
        let left = (0..facts.commands.len())
            .filter(|k| facts.commands[*k].span.end <= start)
            .max_by_key(|k| (facts.commands[*k].span.end, facts.commands[*k].span.start))?;
        let p = &facts.commands[left];
        let between = text.get(p.span.end..start)?.replace("2>/dev/null", "");
        if !matches!(between.trim(), "|" | "|&") {
            return None;
        }
        if let Some(g) = facts.git_calls.iter().find(|g| g.command == left) {
            return prints_ids(g).then_some(Oid::Strong);
        }
        let (name, _) = program(p)?;
        if matches!(name, "echo" | "printf") {
            return variable(&text[p.span.clone()]);
        }
        if !FILTERS.contains(&name) {
            return None;
        }
        right = left;
    }
    None
}

/// The first variable in `t` holds an ID.
fn variable(t: &str) -> Option<Oid> {
    let v = t.split_once('$')?.1.trim_start_matches('{');
    oid_name(&v[..name_len(v)])
}

/// Git commands whose lines start with a full object ID.
fn prints_ids(g: &GitCall) -> bool {
    let args: Vec<&str> = g.args.iter().map(|w| w.display()).collect();
    let any = |starts: &[&str]| args.iter().any(|a| starts.iter().any(|s| a.starts_with(s)));
    match g.sub_text() {
        Some("rev-parse") => {
            !any(&["--short", "--abbrev", "--show", "--git", "--is"])
                && args.iter().any(|a| !a.starts_with('-'))
        }
        Some("rev-list") => !any(&["--count", "--oneline", "--abbrev", "--pretty", "--format"]),
        Some("ls-remote" | "hash-object" | "merge-base" | "write-tree" | "commit-tree") => true,
        Some("show-ref") => !any(&["--abbrev", "--hash=", "--exists"]),
        Some("log" | "show") => args.iter().any(|a| {
            a.split_once('=').is_some_and(|(k, v)| {
                let v = v.trim_start_matches(['"', '\'']);
                let v = v
                    .trim_start_matches("format:")
                    .trim_start_matches("tformat:");
                matches!(k, "--format" | "--pretty")
                    && ["%H", "%T", "%P"].iter().any(|f| v.starts_with(f))
            })
        }),
        Some("for-each-ref") => args.iter().any(|a| {
            a.strip_prefix("--format=").is_some_and(|f| {
                f.trim_start_matches(['"', '\''])
                    .starts_with("%(objectname)")
            })
        }),
        _ => false,
    }
}

/// `printf 'blob %s\0' "$n" | cat - f | sha1sum`.
pub(super) fn hashing(text: &str, facts: &Facts, out: &mut Vec<Found>) {
    for c in &facts.commands {
        let Some(("printf" | "echo", args)) = program(c) else {
            continue;
        };
        let Some(w) = args.iter().find(|w| !w.raw.starts_with('-')) else {
            continue;
        };
        let raw = w.raw.trim_matches(['"', '\'']);
        if !is_header(raw, raw) || !facts.commands.iter().any(|s| s.span != c.span && sha1(s)) {
            continue;
        }
        let close = |s: &CommandCall| {
            s.span.start >= c.span.start
                && text[c.span.start..s.span.start].matches('\n').count() <= 5
        };
        if facts.commands.iter().any(|s| sha1(s) && close(s))
            && !near(text, c.span.clone(), 5, |t| {
                t.to_ascii_lowercase().contains("sha256")
            })
        {
            push(out, text, w.span.clone(), Oid::Strong);
        }
    }
}

/// A command that prints a SHA-1 digest. `shasum` does so by default.
fn sha1(c: &CommandCall) -> bool {
    let Some((name, args)) = program(c) else {
        return false;
    };
    let has = |t: &str| args.iter().any(|w| w.is(t));
    match name {
        "sha1sum" | "gsha1sum" | "sha1" => true,
        "shasum" => !args.iter().any(|w| w.display().starts_with("-a")) || has("1") || has("-a1"),
        "openssl" => has("sha1") || has("-sha1"),
        _ => false,
    }
}

/// Region bytes outside comments, per line.
pub(super) fn parts(text: &str) -> Vec<Range<usize>> {
    let parts = super::super::g32xx::uncommented(text, false);
    debug_assert!(parts.iter().all(|p| line_start(text, p.start) == p.start));
    parts
}
