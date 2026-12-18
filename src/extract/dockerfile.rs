//! Dockerfile → one unit per stage (`FROM`), `RUN` regions in order
//! (arch §6.2). Shell-form `RUN` text is kept in place (identity map):
//! `\`-newline is a line continuation for sh as well. Length-preserving
//! normalisation blanks BuildKit flags and comment lines inside a continued
//! instruction. `SHELL` switches the language; heredoc bodies are regions.

use super::{Extracted, Lang, Region, SpanMap, Unit};

struct Line<'a> {
    start: usize,
    text: &'a str,
}

fn lines(src: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    for piece in src.split_inclusive('\n') {
        out.push(Line {
            start,
            text: piece.trim_end_matches(['\n', '\r']),
        });
        start += piece.len();
    }
    out
}

pub(super) fn extract(src: &str) -> Extracted {
    let ls = lines(src);
    let escape = parser_escape(&ls);
    let mut units: Vec<Unit> = Vec::new();
    let mut lang = Lang::Sh;
    let mut stage = 0usize;
    let mut i = 0;
    while i < ls.len() {
        let line = &ls[i];
        let t = line.text.trim_start();
        if t.is_empty() || t.starts_with('#') {
            i += 1;
            continue;
        }
        let kw_end = t.find(char::is_whitespace).unwrap_or(t.len());
        let kw = t[..kw_end].to_ascii_uppercase();
        let args_off = line.start + (line.text.len() - t.len()) + kw_end;

        // Heredoc RUN: body lines up to the delimiter.
        if kw == "RUN"
            && let Some((delim, strip_tabs, interp)) =
                heredoc(&src[args_off..line.start + line.text.len()])
        {
            let mut j = i + 1;
            while j < ls.len() {
                let l = if strip_tabs {
                    ls[j].text.trim_start_matches('\t')
                } else {
                    ls[j].text
                };
                if l == delim {
                    break;
                }
                j += 1;
            }
            if j > i + 1 {
                let body = ls[i + 1].start..ls[j - 1].start + ls[j - 1].text.len();
                let body_lang = match interp {
                    None => lang,
                    Some(p) => super::yaml_shell_lang(p),
                };
                push_region(
                    &mut units,
                    stage,
                    src,
                    body.start,
                    src[body].to_string(),
                    body_lang,
                    "RUN heredoc",
                );
            }
            i = j + 1;
            continue;
        }

        // Continuation lines (comments and blank lines inside are skipped by Docker).
        let mut end = i;
        while end + 1 < ls.len() && ends_with_escape(ls[end].text, escape) {
            end += 1;
            while end + 1 < ls.len() && is_skippable(ls[end].text) {
                end += 1;
            }
        }
        let instr_end = ls[end].start + ls[end].text.len();
        match kw.as_str() {
            "FROM" => {
                stage = units.len();
                let image = src[args_off..instr_end].trim().to_string();
                units.push(Unit {
                    name: format!("stage {stage}: FROM {image}"),
                    regions: Vec::new(),
                });
                lang = Lang::Sh;
            }
            "SHELL" => {
                let argv = json_argv(src[args_off..instr_end].trim());
                lang = argv.first().map_or(Lang::Sh, |p| super::yaml_shell_lang(p));
            }
            "RUN" => {
                let mut text = src[args_off..instr_end].to_string();
                blank_flags(&mut text);
                blank_inner_comments(&mut text, &ls[i + 1..=end], args_off);
                if escape == '`' {
                    // Windows escape char: not a shell continuation
                    text = text.replace("`\n", " \n").replace("`\r\n", " \r\n");
                }
                let trimmed = text.trim_start();
                if trimmed.starts_with('[') {
                    run_exec_form(
                        &mut units,
                        stage,
                        trimmed,
                        args_off + (text.len() - trimmed.len()),
                        src,
                    );
                } else {
                    push_region(&mut units, stage, src, args_off, text, lang, "RUN");
                }
            }
            _ => {}
        }
        i = end + 1;
    }
    Extracted {
        units: units
            .into_iter()
            .filter(|u| !u.regions.is_empty())
            .collect(),
        diags: Vec::new(),
    }
}

fn push_region(
    units: &mut Vec<Unit>,
    stage: usize,
    src: &str,
    file_off: usize,
    text: String,
    lang: Lang,
    what: &str,
) {
    if units.is_empty() {
        units.push(Unit {
            name: "stage 0".into(),
            regions: Vec::new(),
        });
    }
    let line = src[..file_off].matches('\n').count() + 1;
    let idx = stage.min(units.len() - 1);
    let unit = &mut units[idx];
    unit.regions.push(Region {
        lang,
        text,
        map: SpanMap::identity(file_off),
        origin: format!("{what} (line {line})"),
        approx: false,
        degraded: false,
        new_session: true,
    });
}

/// `RUN ["sh", "-c", "script"]` → the script; other argv → joined, approximate.
fn run_exec_form(units: &mut Vec<Unit>, stage: usize, text: &str, off: usize, src: &str) {
    let argv = json_argv(text);
    let shell = argv
        .first()
        .is_some_and(|p| matches!(p.rsplit('/').next().unwrap_or(p), "sh" | "bash" | "dash"));
    let dash_c = argv
        .get(1)
        .is_some_and(|f| f.starts_with('-') && f.ends_with('c'));
    if shell && dash_c && argv.len() >= 3 {
        let script = &argv[2];
        // exact in place when the JSON string has no escapes
        let quoted = format!("\"{script}\"");
        if let Some(p) = text.find(&quoted) {
            push_region(
                units,
                stage,
                src,
                off + p + 1,
                script.clone(),
                Lang::Sh,
                "RUN exec form",
            );
            return;
        }
    }
    if argv.is_empty() {
        return;
    }
    push_region(
        units,
        stage,
        src,
        off,
        argv.join(" "),
        Lang::Sh,
        "RUN exec form",
    );
    if let Some(r) = units.get_mut(stage).and_then(|u| u.regions.last_mut()) {
        r.map = SpanMap::Point(off);
        r.approx = true;
    }
}

/// Minimal JSON string-array parser for exec form. Not JSON → empty.
fn json_argv(s: &str) -> Vec<String> {
    let s = s.trim();
    let Some(inner) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        match chars.next() {
            Some('"') => {}
            None => return out,
            Some(_) => return Vec::new(),
        }
        let mut cur = String::new();
        loop {
            match chars.next() {
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => cur.push('\n'),
                    Some('t') => cur.push('\t'),
                    Some(c) => cur.push(c),
                    None => return Vec::new(),
                },
                Some(c) => cur.push(c),
                None => return Vec::new(),
            }
        }
        out.push(cur);
    }
}

/// `# escape=`` ` parser directive (only before any instruction or comment).
fn parser_escape(ls: &[Line<'_>]) -> char {
    for l in ls {
        let t = l.text.trim();
        let Some(d) = t.strip_prefix('#') else {
            break;
        };
        let d = d.trim().to_ascii_lowercase();
        if let Some(v) = d.strip_prefix("escape=") {
            return if v.trim() == "`" { '`' } else { '\\' };
        }
        if !d.contains('=') {
            break;
        }
    }
    '\\'
}

fn ends_with_escape(line: &str, esc: char) -> bool {
    line.trim_end().ends_with(esc)
}

fn is_skippable(line: &str) -> bool {
    let t = line.trim_start();
    t.is_empty() || t.starts_with('#')
}

/// Blank leading `--mount=…`/`--network=…` flags in place.
fn blank_flags(text: &mut String) {
    let mut b = std::mem::take(text).into_bytes();
    let mut i = 0;
    loop {
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
        if !b[i..].starts_with(b"--") {
            break;
        }
        while i < b.len() && !b[i].is_ascii_whitespace() {
            b[i] = b' ';
            i += 1;
        }
    }
    *text = String::from_utf8(b).unwrap_or_default();
}

/// Comment lines inside a continued RUN are removed by Docker; blank them.
fn blank_inner_comments(text: &mut String, inner: &[Line<'_>], base: usize) {
    let mut b = std::mem::take(text).into_bytes();
    for l in inner {
        if l.text.trim_start().starts_with('#') {
            let s = l.start - base;
            for x in &mut b[s..s + l.text.len()] {
                *x = b' ';
            }
        }
    }
    *text = String::from_utf8(b).unwrap_or_default();
}

/// `<<EOF`, `<<-EOF`, `<<'EOF'`, `python3 <<EOF` → (delimiter, strip tabs, interpreter).
fn heredoc(first: &str) -> Option<(String, bool, Option<&str>)> {
    let mut t = first.trim_start();
    // skip flags
    while t.starts_with("--") {
        t = t
            .split_once(char::is_whitespace)
            .map_or("", |(_, r)| r)
            .trim_start();
    }
    let at = t.find("<<")?;
    let before = t[..at].trim();
    let mut rest = &t[at + 2..];
    let strip = rest.starts_with('-');
    if strip {
        rest = &rest[1..];
    }
    let word: String = rest
        .trim_start_matches(['\'', '"'])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if word.is_empty() {
        return None;
    }
    let interp = (!before.is_empty()).then_some(before);
    Some((word, strip, interp))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at<'a>(src: &'a str, r: &Region, needle: &str) -> &'a str {
        let i = r.text.find(needle).unwrap();
        &src[r.map.to_file_range(i..i + needle.len())]
    }

    #[test]
    fn stages_runs_continuations_and_flags() {
        let src = "\
# syntax=docker/dockerfile:1
FROM debian:12 AS build
RUN --mount=type=cache,target=/var/cache/apt apt-get update && \\
    # comment inside
    git clone https://github.com/git/git.git && \\
    make -C git
FROM alpine
run git init /x
";
        let e = extract(src);
        assert_eq!(e.units.len(), 2);
        assert_eq!(e.units[0].name, "stage 0: FROM debian:12 AS build");
        let r = &e.units[0].regions[0];
        assert!(!r.text.contains("--mount"));
        assert!(!r.text.contains("comment inside"));
        assert_eq!(
            r.text.len(),
            src.find("make -C git").unwrap() + "make -C git".len() - src.find("RUN").unwrap() - 3
        );
        assert_eq!(at(src, r, "git clone"), "git clone");
        assert_eq!(at(src, r, "make -C git"), "make -C git");
        assert_eq!(at(src, &e.units[1].regions[0], "init /x"), "init /x");
    }

    #[test]
    fn exec_form_shell_and_argv() {
        let src = "FROM x\nRUN [\"/bin/sh\", \"-c\", \"git init a && git fetch b\"]\nRUN [\"git\", \"whatchanged\"]\n";
        let e = extract(src);
        let rs = &e.units[0].regions;
        assert_eq!(rs[0].text, "git init a && git fetch b");
        assert_eq!(at(src, &rs[0], "fetch b"), "fetch b");
        assert_eq!(rs[1].text, "git whatchanged");
        assert!(rs[1].approx);
    }

    #[test]
    fn heredoc_and_shell_switch() {
        let src = "FROM x\nRUN <<EOF\ngit init r\ngit -C r log\nEOF\nRUN python3 <<'PY'\nprint(1)\nPY\nSHELL [\"pwsh\", \"-Command\"]\nRUN git init w\n";
        let e = extract(src);
        let rs = &e.units[0].regions;
        assert_eq!(rs[0].text, "git init r\ngit -C r log");
        assert_eq!(rs[0].lang, Lang::Sh);
        assert_eq!(at(src, &rs[0], "-C r log"), "-C r log");
        assert_eq!(rs[1].lang, Lang::Other);
        assert_eq!(rs[2].lang, Lang::Pwsh);
    }

    #[test]
    fn backtick_escape_directive() {
        let src = "# escape=`\nFROM mcr.microsoft.com/windows\nRUN git init a `\n    && git log\n";
        let e = extract(src);
        let r = &e.units[0].regions[0];
        assert!(!r.text.contains('`'));
        assert_eq!(at(src, r, "git log"), "git log");
    }
}
