//! YAML CI files → units of shell regions (arch §6.2, ADR-03).
//!
//! Event-level parse (`saphyr-parser`): a key-path stack, no alias expansion,
//! depth/event limits. Each shell scalar's region and `SpanMap` are re-derived
//! from the source and verified (`yaml_map`). Files the strict YAML 1.2
//! parser rejects go to a line-based fallback, marked `degraded`.

use std::collections::HashMap;
use std::ops::Range;

use saphyr_parser::{Event, Parser, ScalarStyle, Span};

use super::yaml_map::{map_scalar, verify};
use super::{Diag, Extracted, Lang, Region, Seg, SpanMap, Unit, normalize_gha_expressions};
use crate::classify::FileKind;

const MAX_DEPTH: usize = 64;
const MAX_EVENTS: usize = 1_000_000;

/// Keys whose values are shell in generic YAML (arch §6.2).
const SHELL_KEYS: &[&str] = &[
    "run",
    "script",
    "before_script",
    "after_script",
    "command",
    "commands",
    "entrypoint",
    "shell",
];

/// GitLab top-level keys that are not jobs.
const GITLAB_RESERVED: &[&str] = &[
    "default",
    "include",
    "stages",
    "variables",
    "workflow",
    "image",
    "services",
    "cache",
    "before_script",
    "after_script",
    "spec",
    "pages:deploy",
];

/// A non-key scalar with its key path (`["jobs","build","steps","[1]","run"]`).
#[derive(Debug, Clone)]
pub(super) struct Scalar {
    pub path: Vec<String>,
    pub style: ScalarStyle,
    pub value: String,
    /// Byte range of the event span.
    pub span: Range<usize>,
    /// Column (chars) of the mapping key this scalar is the value of.
    pub key_col: Option<usize>,
}

#[derive(Debug)]
enum WalkError {
    TooDeep,
    TooManyEvents,
    Scan { line: usize, info: String },
}

enum Frame {
    Map {
        key: Option<String>,
        key_col: Option<usize>,
        want_key: bool,
        skip: bool,
    },
    Seq {
        idx: usize,
        skip: bool,
    },
}

impl Frame {
    fn skip(&self) -> bool {
        match self {
            Frame::Map { skip, .. } | Frame::Seq { skip, .. } => *skip,
        }
    }
}

/// `Marker::index()` counts chars; offsets here are bytes.
struct CharMap(Vec<u32>, usize);

impl CharMap {
    fn new(src: &str) -> CharMap {
        if src.is_ascii() {
            return CharMap(Vec::new(), src.len());
        }
        let mut t: Vec<u32> = src.char_indices().map(|(b, _)| b as u32).collect();
        t.push(src.len() as u32);
        CharMap(t, src.len())
    }
    fn byte(&self, c: usize) -> usize {
        if self.0.is_empty() {
            c.min(self.1)
        } else {
            self.0[c.min(self.0.len() - 1)] as usize
        }
    }
}

fn walk(src: &str) -> Result<Vec<Scalar>, WalkError> {
    let cm = CharMap::new(src);
    let mut out = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut events = 0usize;
    for ev in Parser::new_from_str(src) {
        let (ev, span): (Event, Span) = ev.map_err(|e| WalkError::Scan {
            line: e.marker().line(),
            info: e.info().to_string(),
        })?;
        events += 1;
        if events > MAX_EVENTS {
            return Err(WalkError::TooManyEvents);
        }
        let parent_skip = frames.last().is_some_and(Frame::skip);
        match ev {
            Event::DocumentStart(_) => frames.clear(),
            Event::Alias(_) => advance(&mut frames),
            Event::Scalar(v, style, _, _) => {
                if let Some(Frame::Map {
                    key,
                    key_col,
                    want_key: want @ true,
                    ..
                }) = frames.last_mut()
                {
                    *key = Some(v.into_owned());
                    *key_col = Some(span.start.col());
                    *want = false;
                    continue;
                }
                if !parent_skip {
                    let key_col = match frames.last() {
                        Some(Frame::Map { key_col, .. }) => *key_col,
                        _ => None,
                    };
                    out.push(Scalar {
                        path: path_of(&frames),
                        style,
                        value: v.into_owned(),
                        span: cm.byte(span.start.index())..cm.byte(span.end.index()),
                        key_col,
                    });
                }
                advance(&mut frames);
            }
            Event::SequenceStart(_, ref tag) | Event::MappingStart(_, ref tag) => {
                // GitLab `!reference [job, key]` lists names, not shell lines.
                let skip = parent_skip || tag.as_ref().is_some_and(|t| t.suffix == "reference");
                if matches!(ev, Event::SequenceStart(..)) {
                    frames.push(Frame::Seq { idx: 0, skip });
                } else {
                    frames.push(Frame::Map {
                        key: None,
                        key_col: None,
                        want_key: true,
                        skip,
                    });
                }
                if frames.len() > MAX_DEPTH {
                    return Err(WalkError::TooDeep);
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                frames.pop();
                advance(&mut frames);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Every value with its key path and byte range; `None` if the file cannot be
/// parsed.
pub(super) fn scalars(src: &str) -> Option<Vec<Scalar>> {
    walk(src).ok()
}

fn path_of(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .map(|f| match f {
            Frame::Map { key, .. } => key.clone().unwrap_or_else(|| "?".into()),
            Frame::Seq { idx, .. } => format!("[{idx}]"),
        })
        .collect()
}

fn advance(frames: &mut [Frame]) {
    match frames.last_mut() {
        Some(Frame::Map { want_key, key, .. }) => {
            if *want_key {
                *key = Some("<complex>".into());
                *want_key = false;
            } else {
                *want_key = true;
            }
        }
        Some(Frame::Seq { idx, .. }) => *idx += 1,
        None => {}
    }
}

/// `jobs.build.steps[1].run`
fn fmt_path(path: &[String]) -> String {
    let mut s = String::new();
    for p in path {
        if !p.starts_with('[') && !s.is_empty() {
            s.push('.');
        }
        s.push_str(p);
    }
    s
}

fn last_key(path: &[String]) -> Option<&str> {
    path.iter()
        .rev()
        .find(|p| !p.starts_with('['))
        .map(String::as_str)
}

// ---------------------------------------------------------------- regions

fn region(src: &str, s: &Scalar, lang: Lang, gha: bool) -> Region {
    let (text, map, approx) = match map_scalar(src, s) {
        Ok(m) if verify(src, &m).is_ok() => {
            let map = match m.segs.as_slice() {
                [one] if one.direct && one.reg.start == 0 => SpanMap::identity(one.file.start),
                _ => SpanMap::Segments(m.segs),
            };
            (m.text, map, false)
        }
        _ => (s.value.clone(), SpanMap::Point(s.span.start), true),
    };
    let text = if gha {
        normalize_gha_expressions(&text)
    } else {
        text
    };
    Region {
        lang,
        text,
        map,
        origin: fmt_path(&s.path),
        approx,
        degraded: false,
        new_session: true,
    }
}

pub(super) fn shell_lang(value: &str) -> Lang {
    let first = value.split_whitespace().next().unwrap_or("");
    let base = first.rsplit(['/', '\\']).next().unwrap_or(first);
    match base.trim_end_matches(".exe") {
        "bash" | "sh" | "dash" | "ksh" | "zsh" => Lang::Sh,
        "pwsh" | "powershell" => Lang::Pwsh,
        "cmd" => Lang::Cmd,
        _ => Lang::Other,
    }
}

pub(super) fn extract(kind: FileKind, src: &str) -> Extracted {
    let scalars = match walk(src) {
        Ok(s) => s,
        Err(WalkError::Scan { line, info }) => {
            let mut ex = fallback(src);
            ex.diags.push(Diag {
                code: "yaml-parse",
                message: format!(
                    "YAML parser rejected the file (line {line}: {info}); shell keys read line by line"
                ),
            });
            return ex;
        }
        Err(e) => {
            return Extracted {
                units: Vec::new(),
                diags: vec![Diag {
                    code: "yaml-limit",
                    message: format!("YAML limit exceeded ({e:?}); file not analysed"),
                }],
            };
        }
    };
    let by_path: HashMap<String, &Scalar> =
        scalars.iter().map(|s| (fmt_path(&s.path), s)).collect();
    let get = |p: &str| by_path.get(p).map(|s| s.value.as_str());
    let mut units: Vec<Unit> = Vec::new();
    let mut push = |name: String, r: Region| match units.iter_mut().find(|u| u.name == name) {
        Some(u) => u.regions.push(r),
        None => units.push(Unit {
            name,
            regions: vec![r],
        }),
    };

    match kind {
        FileKind::GhaWorkflow => {
            for s in &scalars {
                let p = &s.path;
                if !(p.len() == 5 && p[0] == "jobs" && p[2] == "steps" && p[4] == "run") {
                    continue;
                }
                let (job, step) = (&p[1], &p[3]);
                let runs_on = get(&format!("jobs.{job}.runs-on"))
                    .or_else(|| get(&format!("jobs.{job}.runs-on[0]")))
                    .unwrap_or("");
                let shell = get(&format!("jobs.{job}.steps{step}.shell"))
                    .or_else(|| get(&format!("jobs.{job}.defaults.run.shell")))
                    .or_else(|| get("defaults.run.shell"));
                let lang = match shell {
                    Some(sh) => shell_lang(sh),
                    None if runs_on.contains("windows") => Lang::Pwsh,
                    None => Lang::Sh,
                };
                push(format!("jobs.{job}"), region(src, s, lang, true));
            }
        }
        FileKind::GhaAction => {
            for s in &scalars {
                let p = &s.path;
                if p.len() == 4 && p[0] == "runs" && p[1] == "steps" && p[3] == "run" {
                    let lang =
                        get(&format!("runs.steps{}.shell", p[2])).map_or(Lang::Sh, shell_lang);
                    push("runs".into(), region(src, s, lang, true));
                }
            }
        }
        FileKind::GitlabCi => gitlab(src, &scalars, &mut push),
        _ => {
            for s in &scalars {
                if last_key(&s.path).is_some_and(|k| SHELL_KEYS.contains(&k)) && !s.value.is_empty()
                {
                    // `shell: bash` names an interpreter, it is not a script.
                    if last_key(&s.path) == Some("shell") && !s.value.contains(char::is_whitespace)
                    {
                        continue;
                    }
                    let keys: Vec<&str> = s
                        .path
                        .iter()
                        .filter(|p| !p.starts_with('['))
                        .map(String::as_str)
                        .take(2)
                        .collect();
                    push(keys.join("."), region(src, s, Lang::Sh, false));
                }
            }
        }
    }
    Extracted {
        units,
        diags: Vec::new(),
    }
}

/// One unit per job: `default.before_script` (unless the job sets its own) +
/// `before_script` + `script` + `after_script` (or `default.after_script`).
fn gitlab(src: &str, scalars: &[Scalar], push: &mut impl FnMut(String, Region)) {
    let section = |prefix: &[&str]| -> Vec<&Scalar> {
        scalars
            .iter()
            .filter(|s| {
                s.path.len() >= prefix.len()
                    && s.path.iter().zip(prefix).all(|(a, b)| a == b)
                    && s.path[prefix.len()..].iter().all(|p| p.starts_with('['))
            })
            .collect()
    };
    let mut jobs: Vec<&str> = Vec::new();
    for s in scalars {
        if let Some(j) = s.path.first()
            && s.path.len() >= 2
            && !GITLAB_RESERVED.contains(&j.as_str())
            && !jobs.contains(&j.as_str())
        {
            jobs.push(j);
        }
    }
    let default_before = {
        let d = section(&["default", "before_script"]);
        if d.is_empty() {
            section(&["before_script"])
        } else {
            d
        }
    };
    let default_after = {
        let d = section(&["default", "after_script"]);
        if d.is_empty() {
            section(&["after_script"])
        } else {
            d
        }
    };
    for job in jobs {
        let own_before = section(&[job, "before_script"]);
        let script = section(&[job, "script"]);
        let own_after = section(&[job, "after_script"]);
        if own_before.is_empty() && script.is_empty() && own_after.is_empty() {
            continue; // not a job (e.g. a variables-only template)
        }
        let before = if own_before.is_empty() {
            &default_before
        } else {
            &own_before
        };
        let after = if own_after.is_empty() {
            &default_after
        } else {
            &own_after
        };
        // before_script + script run in one shell; after_script in a new one.
        let main = before.iter().chain(&script);
        for (k, s) in main.enumerate() {
            let mut r = region(src, s, Lang::Sh, false);
            r.new_session = k == 0;
            push(job.to_string(), r);
        }
        for (k, s) in after.iter().enumerate() {
            let mut r = region(src, s, Lang::Sh, false);
            r.new_session = k == 0;
            push(job.to_string(), r);
        }
    }
}

/// Line-based reading of shell keys for files the parser rejected.
fn fallback(src: &str) -> Extracted {
    let lines: Vec<(usize, &str)> = line_spans(src);
    let mut regions = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (start, line) = lines[i];
        i += 1;
        let indent = line.len() - line.trim_start().len();
        let rest = line[indent..].strip_prefix("- ").unwrap_or(&line[indent..]);
        let key_at = start + (line.len() - rest.len());
        let Some((key, value)) = rest.split_once(':') else {
            continue;
        };
        if !SHELL_KEYS.contains(&key.trim()) {
            continue;
        }
        let v_off = key_at + key.len() + 1;
        let vtrim = value.trim();
        let origin = format!(
            "line {}",
            lines.iter().position(|l| l.0 == start).unwrap_or(0) + 1
        );
        if vtrim.starts_with('|') || vtrim.starts_with('>') {
            let mut text = String::new();
            let mut segs = Vec::new();
            let mut content_indent = None;
            while i < lines.len() {
                let (s, l) = lines[i];
                let ind = l.len() - l.trim_start().len();
                if l.trim().is_empty() {
                    text.push('\n');
                    i += 1;
                    continue;
                }
                if ind <= indent {
                    break;
                }
                let ci = *content_indent.get_or_insert(ind);
                let body = &l[ci.min(ind)..];
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                let r = text.len();
                text.push_str(body);
                segs.push(Seg {
                    reg: r..text.len(),
                    file: s + ci.min(ind)..s + l.len(),
                    direct: true,
                });
                text.push('\n');
                i += 1;
            }
            if !segs.is_empty() {
                regions.push(fallback_region(text, SpanMap::Segments(segs), origin));
            }
        } else if !vtrim.is_empty() {
            let lead = value.len() - value.trim_start().len();
            let unq = vtrim.trim_matches(|c| c == '"' || c == '\'');
            let q = usize::from(unq.len() != vtrim.len());
            regions.push(fallback_region(
                unq.to_string(),
                SpanMap::identity(v_off + lead + q),
                origin,
            ));
        }
    }
    Extracted {
        units: if regions.is_empty() {
            Vec::new()
        } else {
            vec![Unit {
                name: "file".into(),
                regions,
            }]
        },
        diags: Vec::new(),
    }
}

fn fallback_region(text: String, map: SpanMap, origin: String) -> Region {
    Region {
        lang: Lang::Sh,
        text: normalize_gha_expressions(&text),
        map,
        origin,
        approx: false,
        degraded: true,
        new_session: true,
    }
}

/// (start offset, content without terminator) per line.
fn line_spans(src: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    for piece in src.split_inclusive('\n') {
        let content = piece.trim_end_matches(['\n', '\r']);
        out.push((start, content));
        start += piece.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(kind: FileKind, src: &str) -> Extracted {
        let e = extract(kind, src);
        // every region's direct segments must point at identical file text
        for r in e.regions() {
            if let SpanMap::Segments(segs) = &r.map {
                for s in segs.iter().filter(|s| s.direct) {
                    let reg = &r.text[s.reg.clone()];
                    if !reg.contains("_GHAEXPR") {
                        assert_eq!(reg, &src[s.file.clone()], "{}", r.origin);
                    }
                }
            }
        }
        e
    }

    /// File text at the region offset of `needle`.
    fn at<'a>(src: &'a str, r: &Region, needle: &str) -> &'a str {
        let i = r
            .text
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} not in {:?}", r.text));
        let f = r.map.to_file_range(i..i + needle.len());
        &src[f]
    }

    const GHA: &str = "\
on: push
defaults:
  run:
    shell: bash
jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: fetch one sha
        run: |
          git init repo
          git -C repo fetch --depth=1 origin \"${{ github.sha }}\"
      - run: git -c init.defaultBranch=main init x
  win:
    runs-on: windows-latest
    defaults:
      run:
        shell: pwsh
    steps:
      - run: git init w
      - run: git init y
        shell: cmd
";

    #[test]
    fn gha_units_shells_and_spans() {
        let e = ex(FileKind::GhaWorkflow, GHA);
        assert_eq!(e.units.len(), 2);
        let build = &e.units[0];
        assert_eq!(build.name, "jobs.build");
        assert_eq!(build.regions.len(), 2);
        let r = &build.regions[0];
        assert_eq!(r.origin, "jobs.build.steps[1].run");
        assert_eq!(r.lang, Lang::Sh);
        assert_eq!(at(GHA, r, "git -C repo fetch"), "git -C repo fetch");
        assert!(r.text.contains("\"_GHAEXPR"), "expressions normalised");
        assert_eq!(
            r.text.len(),
            "git init repo\ngit -C repo fetch --depth=1 origin \"${{ github.sha }}\"\n".len()
        );
        assert_eq!(at(GHA, &build.regions[1], "init x"), "init x");
        let win = &e.units[1];
        assert_eq!(win.regions[0].lang, Lang::Pwsh, "job defaults");
        assert_eq!(win.regions[1].lang, Lang::Cmd, "step shell wins");
    }

    #[test]
    fn composite_action_steps() {
        let src = "name: x\nruns:\n  using: composite\n  steps:\n    - run: git init a\n      shell: bash\n    - run: Write-Host hi\n      shell: pwsh\n";
        let e = ex(FileKind::GhaAction, src);
        assert_eq!(e.units[0].name, "runs");
        let langs: Vec<_> = e.units[0].regions.iter().map(|r| r.lang).collect();
        assert_eq!(langs, [Lang::Sh, Lang::Pwsh]);
    }

    #[test]
    fn gitlab_jobs_default_scripts_and_reference_tags() {
        let src = "\
default:
  before_script:
    - echo setup
stages: [build]
.tpl:
  script:
    - git init t
build:
  script:
    - !reference [.tpl, script]
    - git fetch origin master
  after_script: git gc
own:
  before_script: [echo mine]
  script: [git status]
variables: {GIT_STRATEGY: fetch}
";
        let e = ex(FileKind::GitlabCi, src);
        let names: Vec<_> = e.units.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, [".tpl", "build", "own"]);
        let build: Vec<_> = e.units[1].regions.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            build,
            ["echo setup", "git fetch origin master", "git gc"],
            "!reference items skipped"
        );
        let own: Vec<_> = e.units[2].regions.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            own,
            ["echo mine", "git status"],
            "job before_script replaces default"
        );
        assert_eq!(at(src, &e.units[1].regions[1], "master"), "master");
    }

    #[test]
    fn generic_yaml_shell_keys() {
        let src = "version: 2.1\njobs:\n  test:\n    steps:\n      - run:\n          command: |\n            git init x\n      - run: 'git it''s'\n    shell: /bin/bash\nservices:\n  app:\n    command: git daemon\n";
        let e = ex(FileKind::GenericYaml, src);
        let names: Vec<_> = e.units.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["jobs.test", "services.app"]);
        let texts: Vec<_> = e.units[0].regions.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["git init x\n", "git it's"]);
        assert_eq!(at(src, &e.units[0].regions[1], "it's"), "it''s");
    }

    #[test]
    fn crlf_unicode_and_quoted_spans() {
        let src = "# ✓ héllo\r\njobs:\r\n  a:\r\n    steps:\r\n      - run: \"echo é && git init\"  # c\r\n";
        let e = ex(FileKind::GhaWorkflow, src);
        let r = &e.units[0].regions[0];
        assert!(!r.approx);
        assert_eq!(at(src, r, "git init"), "git init");
    }

    #[test]
    fn parse_error_falls_back_line_by_line() {
        // strict YAML 1.2 rejects the dedented `]` (Spike 2, finding 7)
        let src = "jobs:\n  img: [\n    'a'\n  ]\n  steps:\n    - run: git init x\n    - run: |\n        git fetch o\n        git log\n";
        let e = ex(FileKind::GhaWorkflow, src);
        assert_eq!(e.diags[0].code, "yaml-parse");
        let rs: Vec<_> = e.regions().collect();
        assert_eq!(rs.len(), 2);
        assert!(rs.iter().all(|r| r.degraded));
        assert_eq!(at(src, rs[0], "init x"), "init x");
        assert_eq!(at(src, rs[1], "git log"), "git log");
    }

    #[test]
    fn depth_limit_is_a_diagnostic() {
        let mut src = String::new();
        for i in 0..80 {
            src.push_str(&" ".repeat(i));
            src.push_str("k:\n");
        }
        let e = extract(FileKind::GenericYaml, &src);
        assert!(e.units.is_empty());
        assert_eq!(e.diags[0].code, "yaml-limit");
    }
}
