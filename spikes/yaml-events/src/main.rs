//! Spike 2: can `saphyr-parser` events give exact file spans for every
//! scalar we care about (`run:`, `script:` ...), so shell facts found inside
//! a YAML value point at the right bytes of the file?
//!
//! Approach: walk events with a key-path stack (no alias expansion), then
//! *re-derive* each scalar's value from the raw source bytes, recording a
//! segment map (region range -> file range) as we go. If the re-derived
//! value equals the parser's value, the map is proven for that scalar.

use std::ops::Range;
use std::time::Instant;

use saphyr_parser::{Event, Parser, ScalarStyle, Span};

// ---------------------------------------------------------------- limits (T3)

#[derive(Clone, Copy)]
pub struct Limits {
    pub max_depth: usize,
    pub max_events: usize,
    pub max_bytes: usize,
}

pub const LIMITS: Limits = Limits {
    max_depth: 64,
    max_events: 1_000_000,
    max_bytes: 2 << 20,
};

// ---------------------------------------------------------------- char -> byte

/// saphyr `Marker::index()` counts chars, not bytes.
struct CharMap {
    /// Byte offset of each char, plus one entry for EOF. Empty when ASCII.
    table: Vec<u32>,
    len: usize,
}

impl CharMap {
    fn new(src: &str) -> Self {
        if src.is_ascii() {
            return CharMap {
                table: Vec::new(),
                len: src.len(),
            };
        }
        let mut table: Vec<u32> = src.char_indices().map(|(b, _)| b as u32).collect();
        table.push(src.len() as u32);
        CharMap {
            table,
            len: src.len(),
        }
    }
    fn byte(&self, char_idx: usize) -> usize {
        if self.table.is_empty() {
            char_idx.min(self.len)
        } else {
            self.table[char_idx.min(self.table.len() - 1)] as usize
        }
    }
}

// ---------------------------------------------------------------- walk

#[derive(Debug, Clone)]
pub struct Scalar {
    pub path: Vec<String>,
    pub style: ScalarStyle,
    pub value: String,
    /// Byte range of the event span (as reported, converted to bytes).
    pub span: Range<usize>,
    /// Column (chars) of the mapping key this scalar is the value of, if any.
    pub key_col: Option<usize>,
    pub line: usize,
}

#[derive(Debug, Default)]
pub struct Walk {
    pub scalars: Vec<Scalar>,
    pub events: usize,
    pub aliases: usize,
    pub anchors: usize,
    pub max_depth: usize,
    pub docs: usize,
}

#[derive(Debug)]
pub enum WalkError {
    TooBig(usize),
    TooDeep(usize),
    TooManyEvents(usize),
    Scan {
        line: usize,
        col: usize,
        info: String,
    },
}

enum Frame {
    Map {
        key: Option<String>,
        key_col: Option<usize>,
        want_key: bool,
    },
    Seq {
        idx: usize,
    },
}

fn path_of(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .map(|f| match f {
            Frame::Map { key, .. } => key.clone().unwrap_or_else(|| "?".into()),
            Frame::Seq { idx } => format!("[{idx}]"),
        })
        .collect()
}

/// After a complete value (scalar, alias, or collection end) in the parent.
fn advance(frames: &mut [Frame]) {
    match frames.last_mut() {
        Some(Frame::Map { want_key, key, .. }) => {
            if *want_key {
                // complex (non-scalar) key finished
                *key = Some("<complex>".into());
                *want_key = false;
            } else {
                *want_key = true;
            }
        }
        Some(Frame::Seq { idx }) => *idx += 1,
        None => {}
    }
}

pub fn walk(src: &str, lim: Limits) -> Result<Walk, WalkError> {
    if src.len() > lim.max_bytes {
        return Err(WalkError::TooBig(src.len()));
    }
    let cm = CharMap::new(src);
    let mut w = Walk::default();
    let mut frames: Vec<Frame> = Vec::new();
    for ev in Parser::new_from_str(src) {
        let (ev, span): (Event, Span) = ev.map_err(|e| WalkError::Scan {
            line: e.marker().line(),
            col: e.marker().col(),
            info: e.info().to_string(),
        })?;
        w.events += 1;
        if w.events > lim.max_events {
            return Err(WalkError::TooManyEvents(w.events));
        }
        match ev {
            Event::DocumentStart(_) => {
                w.docs += 1;
                frames.clear();
            }
            Event::Alias(_) => {
                w.aliases += 1;
                advance(&mut frames);
            }
            Event::Scalar(v, style, anchor, _tag) => {
                if anchor != 0 {
                    w.anchors += 1;
                }
                let is_key = matches!(frames.last(), Some(Frame::Map { want_key: true, .. }));
                if is_key {
                    if let Some(Frame::Map {
                        key,
                        key_col,
                        want_key,
                    }) = frames.last_mut()
                    {
                        *key = Some(v.into_owned());
                        *key_col = Some(span.start.col());
                        *want_key = false;
                    }
                } else {
                    let key_col = match frames.last() {
                        Some(Frame::Map { key_col, .. }) => *key_col,
                        _ => None,
                    };
                    w.scalars.push(Scalar {
                        path: path_of(&frames),
                        style,
                        value: v.into_owned(),
                        span: cm.byte(span.start.index())..cm.byte(span.end.index()),
                        key_col,
                        line: span.start.line(),
                    });
                    advance(&mut frames);
                }
            }
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                if anchor != 0 {
                    w.anchors += 1;
                }
                if matches!(ev, Event::SequenceStart(..)) {
                    frames.push(Frame::Seq { idx: 0 });
                } else {
                    frames.push(Frame::Map {
                        key: None,
                        key_col: None,
                        want_key: true,
                    });
                }
                w.max_depth = w.max_depth.max(frames.len());
                if frames.len() > lim.max_depth {
                    return Err(WalkError::TooDeep(frames.len()));
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                frames.pop();
                advance(&mut frames);
            }
            _ => {}
        }
    }
    Ok(w)
}

// ---------------------------------------------------------------- span map

/// One piece of the region (the scalar's value) and where it came from.
/// `direct`: region text == file text byte-for-byte. Otherwise it is an
/// escape (`\n`, `''`, `\x41` ...) and the region piece maps to the whole
/// escape sequence in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Seg {
    pub reg: Range<usize>,
    pub file: Range<usize>,
    pub direct: bool,
}

#[derive(Debug)]
pub struct Mapped {
    pub text: String,
    pub segs: Vec<Seg>,
}

#[derive(Debug, PartialEq)]
pub enum MapFail {
    NoIndicator,
    Mismatch,
    Unsupported(&'static str),
}

struct Builder {
    text: String,
    segs: Vec<Seg>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            text: String::new(),
            segs: Vec::new(),
        }
    }
    /// Copy file bytes `r` verbatim.
    fn copy(&mut self, src: &str, r: Range<usize>) {
        if r.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(&src[r.clone()]);
        // merge with previous direct seg if contiguous on both sides
        if let Some(last) = self.segs.last_mut()
            && last.direct
            && last.reg.end == start
            && last.file.end == r.start
        {
            last.reg.end = self.text.len();
            last.file.end = r.end;
            return;
        }
        self.segs.push(Seg {
            reg: start..self.text.len(),
            file: r,
            direct: true,
        });
    }
    /// Emit `s` that stands for the escape sequence at file range `r`.
    fn escape(&mut self, s: &str, r: Range<usize>) {
        let start = self.text.len();
        self.text.push_str(s);
        self.segs.push(Seg {
            reg: start..self.text.len(),
            file: r,
            direct: false,
        });
    }
    /// Separator produced by folding/joining (space or newline): unmapped.
    fn sep(&mut self, s: &str) {
        self.text.push_str(s);
    }
}

/// Lines of `src` starting at byte `from`: (start, content_end, next_start).
fn lines_from(src: &str, from: usize) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
    let b = src.as_bytes();
    let mut pos = from;
    std::iter::from_fn(move || {
        if pos >= b.len() {
            return None;
        }
        let start = pos;
        let mut i = pos;
        while i < b.len() && b[i] != b'\n' && b[i] != b'\r' {
            i += 1;
        }
        let end = i;
        if i < b.len() {
            i += if b[i] == b'\r' && i + 1 < b.len() && b[i + 1] == b'\n' {
                2
            } else {
                1
            };
        }
        pos = i;
        Some((start, end, i))
    })
}

fn is_doc_marker(line: &[u8]) -> bool {
    (line.starts_with(b"---") || line.starts_with(b"..."))
        && (line.len() == 3 || matches!(line[3], b' ' | b'\t'))
}

pub fn map_scalar(src: &str, s: &Scalar) -> Result<Mapped, MapFail> {
    if s.style == ScalarStyle::Plain && s.value.is_empty() {
        // implicit null (`key:` with no value, `{{ x }}` templates): nothing to map
        return Ok(Mapped {
            text: String::new(),
            segs: Vec::new(),
        });
    }
    let m = match s.style {
        ScalarStyle::Literal | ScalarStyle::Folded => map_block(src, s)?,
        ScalarStyle::Plain => map_flow(src, skip_props(src, s.span.start)..s.span.end, Quote::None),
        ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => {
            // The reported end can run past the closing quote (into trailing
            // spaces before a comment), so find the closing quote ourselves.
            let q = if s.style == ScalarStyle::SingleQuoted {
                Quote::Single
            } else {
                Quote::Double
            };
            let open = skip_props(src, s.span.start);
            let close = quoted_end(src.as_bytes(), open, q).ok_or(MapFail::Mismatch)?;
            map_flow(src, open + 1..close, q)
        }
    };
    if m.text != s.value {
        return Err(MapFail::Mismatch);
    }
    Ok(m)
}

/// Skip node properties (`!tag`, `&anchor`) that the span may start with.
fn skip_props(src: &str, mut p: usize) -> usize {
    let b = src.as_bytes();
    while p < b.len() && (b[p] == b'!' || b[p] == b'&') {
        while p < b.len() && !matches!(b[p], b' ' | b'\t' | b'\n' | b'\r') {
            p += 1;
        }
        while p < b.len() && matches!(b[p], b' ' | b'\t') {
            p += 1;
        }
    }
    p
}

/// Byte index of the closing quote of the quoted scalar opening at `open`.
fn quoted_end(b: &[u8], open: usize, q: Quote) -> Option<usize> {
    let mut i = open + 1;
    while i < b.len() {
        match (q, b[i]) {
            (Quote::Single, b'\'') if b.get(i + 1) == Some(&b'\'') => i += 2,
            (Quote::Single, b'\'') | (Quote::Double, b'"') => return Some(i),
            (Quote::Double, b'\\') => i += 2,
            _ => i += 1,
        }
    }
    None
}

// ---- block scalars (| and >), YAML 1.2 §8.1, libyaml's folding algorithm

fn map_block(src: &str, s: &Scalar) -> Result<Mapped, MapFail> {
    let b = src.as_bytes();
    let mut p = s.span.start;
    // The span should start at the indicator; tolerate a tag/anchor before it.
    while p < b.len() && b[p] != b'|' && b[p] != b'>' && b[p] != b'\n' {
        p += 1;
    }
    if p >= b.len() || (b[p] != b'|' && b[p] != b'>') {
        return Err(MapFail::NoIndicator);
    }
    let literal = b[p] == b'|';
    p += 1;
    let (mut chomp, mut explicit) = (0i8, 0usize); // chomp: -1 strip, 0 clip, 1 keep
    for _ in 0..2 {
        match b.get(p) {
            Some(b'+') => chomp = 1,
            Some(b'-') => chomp = -1,
            Some(c @ b'1'..=b'9') => explicit = (c - b'0') as usize,
            _ => break,
        }
        p += 1;
    }
    // rest of header line (spaces, comment) is skipped
    let body = match lines_from(src, p).next() {
        Some((_, _, next)) => next,
        None => b.len(),
    };
    if explicit == 0 {
        let min = if s.path.is_empty() { 0 } else { 1 };
        return block_with_indent(src, body, literal, chomp, None, min);
    }
    // Explicit indentation: parent indent is not in the events; try candidates.
    let line_start = src[..s.span.start].rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let line_indent = b[line_start..].iter().take_while(|&&c| c == b' ').count();
    let mut cands = vec![];
    if let Some(k) = s.key_col {
        cands.push(k);
    }
    cands.extend([line_indent, line_indent + 2, 0]);
    for parent in cands {
        if let Ok(m) = block_with_indent(src, body, literal, chomp, Some(parent + explicit), 0)
            && m.text == s.value
        {
            return Ok(m);
        }
    }
    Err(MapFail::Unsupported("explicit indent"))
}

fn block_with_indent(
    src: &str,
    body: usize,
    literal: bool,
    chomp: i8,
    fixed: Option<usize>,
    min: usize,
) -> Result<Mapped, MapFail> {
    let b = src.as_bytes();
    let indent = match fixed {
        Some(i) => i,
        None => {
            // auto-detect: first non-blank line's indentation (>= blank lines')
            let mut max_blank = 0;
            let mut found = None;
            for (st, en, _) in lines_from(src, body) {
                let sp = b[st..en].iter().take_while(|&&c| c == b' ').count();
                if st + sp == en {
                    max_blank = max_blank.max(sp);
                    continue;
                }
                found = Some(sp);
                break;
            }
            match found {
                Some(sp) => sp.max(max_blank).max(min),
                None => max_blank.max(min),
            }
        }
    };
    let mut out = Builder::new();
    let mut leading_break = String::new();
    let mut trailing_breaks = String::new();
    let mut leading_blank = false;
    for (st, en, _) in lines_from(src, body) {
        let line = &b[st..en];
        if is_doc_marker(line) {
            break;
        }
        let sp = line.iter().take_while(|&&c| c == b' ').count();
        // Empty line: only spaces, and no more of them than the indentation.
        // (Extra spaces past the indentation are content in a block scalar.)
        if sp == line.len() && sp <= indent {
            // empty line (only indentation)
            trailing_breaks.push('\n');
            continue;
        }
        if sp < indent {
            break; // dedent ends the scalar
        }
        let content = st + indent..en;
        let trailing_blank = matches!(b[content.start], b' ' | b'\t');
        if !literal && leading_break == "\n" && !leading_blank && !trailing_blank {
            if trailing_breaks.is_empty() {
                out.sep(" ");
            }
            leading_break.clear();
        } else {
            out.sep(&leading_break);
            leading_break.clear();
        }
        out.sep(&trailing_breaks);
        trailing_breaks.clear();
        leading_blank = trailing_blank;
        out.copy(src, content);
        leading_break.push('\n');
    }
    if chomp != -1 {
        out.sep(&leading_break);
    }
    if chomp == 1 {
        out.sep(&trailing_breaks);
    }
    Ok(Mapped {
        text: out.text,
        segs: out.segs,
    })
}

// ---- flow scalars: plain, 'single', "double" (YAML 1.2 §7.3 line folding)

#[derive(Clone, Copy, PartialEq)]
enum Quote {
    None,
    Single,
    Double,
}

fn map_flow(src: &str, r: Range<usize>, q: Quote) -> Mapped {
    let b = src.as_bytes();
    let mut out = Builder::new();
    let mut i = r.start;
    let end = r.end;
    let ws = |c: u8| c == b' ' || c == b'\t';
    while i < end {
        let c = b[i];
        if c == b'\n' || c == b'\r' {
            // fold: trim trailing ws already emitted, count breaks, skip indent
            trim_trailing_ws(&mut out);
            let mut breaks = 0;
            while i < end && (b[i] == b'\n' || b[i] == b'\r' || ws(b[i])) {
                if b[i] == b'\n' || (b[i] == b'\r' && b.get(i + 1) != Some(&b'\n')) {
                    breaks += 1;
                }
                i += 1;
            }
            if breaks == 1 {
                out.sep(" ");
            } else {
                for _ in 1..breaks {
                    out.sep("\n");
                }
            }
            continue;
        }
        if q == Quote::Single && c == b'\'' && b.get(i + 1) == Some(&b'\'') {
            out.escape("'", i..i + 2);
            i += 2;
            continue;
        }
        if q == Quote::Double && c == b'\\' {
            i = double_escape(src, i, end, &mut out);
            continue;
        }
        // copy a run up to the next special byte
        let st = i;
        while i < end {
            let c = b[i];
            if c == b'\n'
                || c == b'\r'
                || (q == Quote::Single && c == b'\'')
                || (q == Quote::Double && c == b'\\')
            {
                break;
            }
            i += 1;
        }
        if i == st {
            // lone quote char inside single-quoted (shouldn't happen) — copy it
            i += 1;
        }
        out.copy(src, st..i);
    }
    Mapped {
        text: out.text,
        segs: out.segs,
    }
}

/// Trailing spaces/tabs before a line break are not content in flow scalars.
fn trim_trailing_ws(out: &mut Builder) {
    let keep = out.text.trim_end_matches([' ', '\t']).len();
    if keep == out.text.len() {
        return;
    }
    out.text.truncate(keep);
    while let Some(last) = out.segs.last_mut() {
        if last.reg.start >= keep {
            out.segs.pop();
        } else {
            if last.reg.end > keep {
                let cut = last.reg.end - keep;
                last.reg.end = keep;
                if last.direct {
                    last.file.end -= cut;
                }
            }
            break;
        }
    }
}

fn double_escape(src: &str, i: usize, end: usize, out: &mut Builder) -> usize {
    let b = src.as_bytes();
    let Some(&e) = b.get(i + 1) else { return end };
    let simple = match e {
        b'0' => Some("\0"),
        b'a' => Some("\x07"),
        b'b' => Some("\x08"),
        b't' | b'\t' => Some("\t"),
        b'n' => Some("\n"),
        b'v' => Some("\x0b"),
        b'f' => Some("\x0c"),
        b'r' => Some("\r"),
        b'e' => Some("\x1b"),
        b' ' => Some(" "),
        b'"' => Some("\""),
        b'/' => Some("/"),
        b'\\' => Some("\\"),
        b'N' => Some("\u{85}"),
        b'_' => Some("\u{a0}"),
        b'L' => Some("\u{2028}"),
        b'P' => Some("\u{2029}"),
        _ => None,
    };
    if let Some(s) = simple {
        out.escape(s, i..i + 2);
        return i + 2;
    }
    let hex = match e {
        b'x' => 2,
        b'u' => 4,
        b'U' => 8,
        _ => 0,
    };
    if hex > 0 {
        let h = &src[i + 2..(i + 2 + hex).min(end)];
        if let Some(ch) = u32::from_str_radix(h, 16).ok().and_then(char::from_u32) {
            out.escape(ch.encode_utf8(&mut [0; 4]), i..i + 2 + hex);
        }
        return i + 2 + hex;
    }
    if e == b'\n' || e == b'\r' {
        // escaped line break: no separator, skip break + leading ws on next line
        let mut j = i + 1;
        if b[j] == b'\r' && b.get(j + 1) == Some(&b'\n') {
            j += 1;
        }
        j += 1;
        // further empty lines still fold to \n each
        while j < end && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        return j;
    }
    out.escape("\u{fffd}", i..i + 2);
    i + 2
}

// ---------------------------------------------------------------- checks

/// Every direct seg must match the file, segs must be ordered, and every
/// region byte not in a seg must be a fold separator (' ' or '\n').
pub fn verify(src: &str, m: &Mapped) -> Result<(), String> {
    let mut covered = vec![false; m.text.len()];
    let mut last_file = 0;
    for s in &m.segs {
        if s.file.start < last_file {
            return Err(format!("seg out of order: {s:?}"));
        }
        last_file = s.file.end;
        if s.direct && m.text[s.reg.clone()] != src[s.file.clone()] {
            return Err(format!("seg text differs: {s:?}"));
        }
        covered[s.reg.clone()].iter_mut().for_each(|c| *c = true);
    }
    for (i, c) in m.text.bytes().enumerate() {
        if !covered[i] && c != b' ' && c != b'\n' {
            return Err(format!("unmapped byte {c:?} at region {i}"));
        }
    }
    Ok(())
}

/// Region offset -> file offset (what `SpanMap` does in the product).
pub fn to_file(m: &Mapped, reg: usize) -> Option<usize> {
    let s = m.segs.iter().find(|s| s.reg.contains(&reg))?;
    Some(if s.direct {
        s.file.start + (reg - s.reg.start)
    } else {
        s.file.start
    })
}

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

pub fn is_shell_path(path: &[String]) -> bool {
    path.iter()
        .rev()
        .find(|p| !p.starts_with('['))
        .is_some_and(|k| SHELL_KEYS.contains(&k.as_str()))
}

// ---------------------------------------------------------------- CLI

fn style_name(s: ScalarStyle) -> &'static str {
    match s {
        ScalarStyle::Plain => "plain",
        ScalarStyle::SingleQuoted => "single",
        ScalarStyle::DoubleQuoted => "double",
        ScalarStyle::Literal => "literal",
        ScalarStyle::Folded => "folded",
    }
}

fn read(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let s = String::from_utf8(bytes).ok()?;
    Some(s.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(s))
}

fn collect(arg: &str, out: &mut Vec<std::path::PathBuf>) {
    if let Some(list) = arg.strip_prefix('@') {
        for l in std::fs::read_to_string(list).unwrap_or_default().lines() {
            if !l.trim().is_empty() {
                out.push(l.trim().into());
            }
        }
        return;
    }
    let p = std::path::Path::new(arg);
    if p.is_file() {
        out.push(p.into());
        return;
    }
    let Ok(rd) = std::fs::read_dir(p) else { return };
    for e in rd.flatten() {
        let ep = e.path();
        let ft = e.file_type().ok();
        if ft.is_some_and(|t| t.is_symlink()) {
            continue;
        }
        if ep.is_dir() {
            if ep.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect(ep.to_str().unwrap_or_default(), out);
        } else if ep.extension().is_some_and(|x| x == "yml" || x == "yaml") {
            out.push(ep);
        }
    }
}

#[derive(Default)]
struct Tally {
    total: usize,
    exact: usize,
    with_escapes: usize,
    fail: usize,
}

fn corpus(args: &[String]) {
    let mut files = Vec::new();
    for a in args {
        collect(a, &mut files);
    }
    files.sort();
    files.dedup();
    let (mut ok, mut errs, mut skipped, mut bytes) = (0, 0, 0, 0usize);
    let mut per_style: std::collections::BTreeMap<&str, Tally> = Default::default();
    let mut shell_style: std::collections::BTreeMap<&str, Tally> = Default::default();
    let mut failures = Vec::new();
    let mut err_kinds: std::collections::BTreeMap<String, usize> = Default::default();
    let (mut aliases, mut anchors, mut max_depth) = (0, 0, 0);
    let t0 = Instant::now();
    let mut parse_time = std::time::Duration::ZERO;
    for f in &files {
        let Some(src) = read(f) else {
            skipped += 1;
            continue;
        };
        bytes += src.len();
        let tp = Instant::now();
        let w = walk(&src, LIMITS);
        parse_time += tp.elapsed();
        let w = match w {
            Ok(w) => w,
            Err(e) => {
                errs += 1;
                let k = match &e {
                    WalkError::Scan { info, .. } => {
                        info.split(':').next().unwrap_or("").to_string()
                    }
                    other => format!("{other:?}"),
                };
                *err_kinds.entry(k).or_default() += 1;
                if std::env::var_os("SHOW_ERRORS").is_some() {
                    eprintln!("ERR {}: {e:?}", f.display());
                }
                continue;
            }
        };
        ok += 1;
        aliases += w.aliases;
        anchors += w.anchors;
        max_depth = max_depth.max(w.max_depth);
        for s in &w.scalars {
            let name = style_name(s.style);
            let res = map_scalar(&src, s)
                .map_err(|e| format!("{e:?}"))
                .and_then(|m| verify(&src, &m).map(|()| m));
            let shell = is_shell_path(&s.path);
            let bump = |t: &mut Tally| {
                t.total += 1;
                match &res {
                    Ok(m) if m.segs.iter().all(|s| s.direct) => t.exact += 1,
                    Ok(_) => t.with_escapes += 1,
                    Err(_) => t.fail += 1,
                }
            };
            bump(per_style.entry(name).or_default());
            if shell {
                bump(shell_style.entry(name).or_default());
            }
            if let Err(e) = &res
                && failures.len() < 40
            {
                failures.push(format!(
                    "{}:{} {} {} {e}",
                    f.display(),
                    s.line,
                    name,
                    s.path.join(".")
                ));
            }
        }
    }
    let el = t0.elapsed();
    println!(
        "files: {} yaml, {ok} parsed, {errs} parse errors, {skipped} unreadable/non-UTF-8",
        files.len()
    );
    println!(
        "bytes: {:.2} MiB; walk {:.0} ms ({:.1} MiB/s); total {:.0} ms",
        bytes as f64 / 1048576.0,
        parse_time.as_secs_f64() * 1e3,
        bytes as f64 / 1048576.0 / parse_time.as_secs_f64().max(1e-9),
        el.as_secs_f64() * 1e3
    );
    println!("anchors {anchors}, aliases {aliases} (not expanded), max depth {max_depth}");
    for (title, map) in [
        ("all scalars", &per_style),
        ("shell-key scalars", &shell_style),
    ] {
        println!("\n{title}:\n  style     total   exact  escapes  FAIL");
        for (k, t) in map.iter() {
            println!(
                "  {k:<8} {:>6} {:>7} {:>8} {:>5}",
                t.total, t.exact, t.with_escapes, t.fail
            );
        }
    }
    if !err_kinds.is_empty() {
        println!("\nparse error kinds:");
        for (k, n) in &err_kinds {
            println!("  {n:>4}  {k}");
        }
    }
    if !failures.is_empty() {
        println!("\nmapping failures (first {}):", failures.len());
        for f in &failures {
            println!("  {f}");
        }
    }
}

fn dump(args: &[String]) {
    for a in args {
        let Some(src) = read(std::path::Path::new(a)) else {
            continue;
        };
        match walk(&src, LIMITS) {
            Err(e) => println!("{a}: {e:?}"),
            Ok(w) => {
                for s in &w.scalars {
                    let ok = match map_scalar(&src, s) {
                        Ok(m) => match verify(&src, &m) {
                            Ok(()) => format!("ok {} segs", m.segs.len()),
                            Err(e) => e,
                        },
                        Err(e) => format!("{e:?}"),
                    };
                    let v: String = s
                        .value
                        .chars()
                        .take(50)
                        .collect::<String>()
                        .escape_debug()
                        .to_string();
                    println!(
                        "{a}:{} {:<7} {} [{}] \"{v}\"",
                        s.line,
                        style_name(s.style),
                        s.path.join("."),
                        ok
                    );
                }
            }
        }
    }
}

fn stress() {
    let time = |name: &str, src: &str| {
        let t = Instant::now();
        let r = walk(
            src,
            Limits {
                max_bytes: usize::MAX,
                ..LIMITS
            },
        );
        let summary = match &r {
            Ok(w) => format!(
                "ok: {} events, {} aliases, depth {}",
                w.events, w.aliases, w.max_depth
            ),
            Err(e) => format!("{e:?}").chars().take(90).collect(),
        };
        println!(
            "{name:<38} {:>6} KiB {:>8.1} ms  {summary}",
            src.len() / 1024,
            t.elapsed().as_secs_f64() * 1e3
        );
    };
    // billion laughs: 9 levels x 9 aliases
    let mut bomb = String::from(
        "a: &a [\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\"]\n",
    );
    for (i, c) in "bcdefghi".chars().enumerate() {
        let p = (b'a' + i as u8) as char;
        bomb.push_str(&format!(
            "{c}: &{c} [*{p},*{p},*{p},*{p},*{p},*{p},*{p},*{p},*{p}]\n"
        ));
    }
    time("alias bomb (9x9)", &bomb);
    for n in [1_000, 100_000] {
        time(
            &format!("flow nesting [[[ x{n}"),
            &format!("{}{}", "[".repeat(n), "]".repeat(n)),
        );
    }
    let mut deep = String::new();
    for i in 0..10_000 {
        deep.push_str(&" ".repeat(i));
        deep.push_str("k:\n");
    }
    time("block nesting k: x10k", &deep);
    time(
        "2 MiB single-line plain",
        &format!("run: echo {}\n", "x".repeat(2 << 20)),
    );
    let mut blk = String::from("run: |\n");
    while blk.len() < 1 << 20 {
        blk.push_str(
            "  git -c init.defaultObjectFormat=sha1 init repo && git -C repo fetch origin\n",
        );
    }
    time("1 MiB literal block", &blk);
    let mut many = String::new();
    while many.len() < 1 << 20 {
        many.push_str("- a: 1\n");
    }
    time("1 MiB of tiny mappings", &many);
    time("1 MiB of documents", &"--- x\n".repeat(1 << 20 >> 3));
    let mut unterminated = String::from("run: \"");
    unterminated.push_str(&"abc\n  ".repeat(100_000));
    time("unterminated double quote", &unterminated);
    let bad: String = (0..1 << 20)
        .map(|i| b"{[\": \n-&*a"[(i * 7919) % 10] as char)
        .collect();
    time("1 MiB pseudo-random YAML chars", &bad);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("dump") => dump(&args[1..]),
        Some("corpus") => corpus(&args[1..]),
        Some("stress") => stress(),
        _ => eprintln!("usage: spike-yaml-events dump FILE... | corpus DIR|@LIST... | stress"),
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse, map every scalar, verify; return (path, value, mapped).
    fn all(src: &str) -> Vec<(String, Scalar, Mapped)> {
        let w = walk(src, LIMITS).expect("parse");
        w.scalars
            .into_iter()
            .map(|s| {
                let m = map_scalar(src, &s).unwrap_or_else(|e| panic!("{e:?} for {s:?}"));
                verify(src, &m).unwrap_or_else(|e| panic!("{e} for {s:?}"));
                (s.path.join("."), s, m)
            })
            .collect()
    }

    fn get<'a>(v: &'a [(String, Scalar, Mapped)], path: &str) -> &'a (String, Scalar, Mapped) {
        v.iter()
            .find(|(p, ..)| p == path)
            .unwrap_or_else(|| panic!("no {path}"))
    }

    /// `needle` in the region must map to the same text in the file.
    fn maps(src: &str, m: &Mapped, needle: &str) {
        let r = m
            .text
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} not in region"));
        let f = to_file(m, r).unwrap();
        assert_eq!(&src[f..f + needle.len()], needle);
    }

    const GHA: &str = "name: ci\non: [push]\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - name: fetch one sha\n        run: |\n          git init repo\n          cd repo\n          git fetch --depth=1 origin \"${{ github.sha }}\"\n\n          git checkout FETCH_HEAD\n      - run: git -c init.defaultBranch=main init x\n";

    #[test]
    fn gha_paths_and_literal_block() {
        let v = all(GHA);
        let (_, s, m) = get(&v, "jobs.build.steps.[1].run");
        assert_eq!(s.style, ScalarStyle::Literal);
        assert!(is_shell_path(&s.path));
        assert_eq!(m.segs.len(), 4, "one seg per content line");
        maps(GHA, m, "git fetch --depth=1");
        maps(GHA, m, "git checkout FETCH_HEAD");
        let (_, s2, m2) = get(&v, "jobs.build.steps.[2].run");
        assert_eq!(s2.style, ScalarStyle::Plain);
        assert_eq!(m2.segs.len(), 1);
        maps(GHA, m2, "init x");
    }

    #[test]
    fn block_chomping_and_indent_indicators() {
        for (src, want) in [
            ("a: |\n  x\n  y\n\n\n", "x\ny\n"),
            ("a: |-\n  x\n  y\n\n", "x\ny"),
            ("a: |+\n  x\n\n\nb: 1\n", "x\n\n\n"),
            ("a: |2\n    x\n  y\n", "  x\ny\n"),
            ("- |1\n  x\n", " x\n"),
            ("a: |  # comment\n  x\n", "x\n"),
            ("a: |\n\n  x\n", "\nx\n"),
            ("a: |\n  x\n    more\n  y\n", "x\n  more\ny\n"),
            ("a: |\n", ""),
            ("--- |\nx\ny\n...\n", "x\ny\n"),
        ] {
            let v = all(src);
            assert_eq!(v[0].1.value, want, "{src:?}");
        }
    }

    #[test]
    fn folded_blocks() {
        for (src, want) in [
            ("a: >\n  one\n  two\n\n  three\n", "one two\nthree\n"),
            (
                "a: >-\n  one\n    indented\n  two\n",
                "one\n  indented\ntwo",
            ),
            ("a: >\n  one\n  \ttab\n", "one\n\ttab\n"),
        ] {
            let v = all(src);
            assert_eq!(v[0].1.value, want, "{src:?}");
        }
    }

    #[test]
    fn flow_scalars_multiline_and_escapes() {
        let src = "a: git -c k=v\n   fetch  \n\n   origin\nb: 'it''s\n  here'\nc: \"tab\\there \\x41\\u00e9 \\\n   joined\"\nd: [git init, \"git push\"]\ne: {run: git gc}\n";
        let v = all(src);
        assert_eq!(get(&v, "a").1.value, "git -c k=v fetch\norigin");
        maps(src, &get(&v, "a").2, "fetch");
        assert_eq!(get(&v, "b").1.value, "it's here");
        assert_eq!(get(&v, "c").1.value, "tab\there Aé joined");
        maps(src, &get(&v, "c").2, "joined");
        assert_eq!(get(&v, "d.[1]").1.value, "git push");
        maps(src, &get(&v, "e.run").2, "git gc");
    }

    #[test]
    fn crlf_and_unicode_offsets_are_bytes() {
        let src = "# héllo wörld ✓\r\nrun: |\r\n  echo ✓\r\n  git init\r\nx: \"é\"\r\n";
        let v = all(src);
        let (_, _, m) = get(&v, "run");
        maps(src, m, "git init");
        maps(src, m, "echo ✓");
        assert_eq!(
            get(&v, "x").1.span.clone().map(|_| ()).count(),
            "\"é\"".len()
        );
    }

    #[test]
    fn aliases_not_expanded_and_anchors_counted() {
        let src =
            ".tpl: &tpl\n  script:\n    - git init\njob:\n  <<: *tpl\n  script: *s\nother: &s x\n";
        // forward alias *s is an error in YAML; use a valid doc instead
        let _ = src;
        let src =
            ".tpl: &tpl\n  script:\n    - git init\njob:\n  <<: *tpl\n  after_script: [git gc]\n";
        let w = walk(src, LIMITS).unwrap();
        assert_eq!((w.anchors, w.aliases), (1, 1));
        let paths: Vec<_> = w.scalars.iter().map(|s| s.path.join(".")).collect();
        assert!(paths.contains(&".tpl.script.[0]".to_string()));
        assert!(
            !paths.iter().any(|p| p.starts_with("job.script")),
            "alias must not be expanded"
        );
    }

    #[test]
    fn limits_trip() {
        let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
        assert!(matches!(walk(&deep, LIMITS), Err(WalkError::TooDeep(_))));
        let big = "a".repeat(LIMITS.max_bytes + 1);
        assert!(matches!(walk(&big, LIMITS), Err(WalkError::TooBig(_))));
    }

    #[test]
    fn gitlab_multi_doc_and_tags() {
        let src = "---\nvariables: {GIT_STRATEGY: fetch}\nbuild:\n  script:\n    - !reference [.setup, script]\n    - git fetch origin master\n---\nx: !!str |\n  git whatchanged\n";
        let v = all(src);
        maps(
            src,
            &get(&v, "build.script.[1]").2,
            "git fetch origin master",
        );
        maps(src, &get(&v, "x").2, "git whatchanged");
    }

    /// Corpus regressions: quoted span runs past the quote before a comment;
    /// a tag at the span start; whitespace-only lines deeper than the indent.
    #[test]
    fn corpus_regressions() {
        let src = "a: \"cargo\" # c\nb: 'x'   # c\nc: !Ubuntu xenial\nd: |\n  one\n    \n  two\n";
        let v = all(src);
        assert_eq!(get(&v, "a").1.value, "cargo");
        assert_eq!(get(&v, "c").1.value, "xenial");
        assert_eq!(get(&v, "d").1.value, "one\n  \ntwo\n");
    }

    /// Strict YAML 1.2: a flow `]` dedented to the key's column is rejected,
    /// though PyYAML and CircleCI accept it. The product needs a fallback.
    #[test]
    fn strict_flow_indent_rejected() {
        let src = "x:\n  img: [\n    'a'\n  ]\n";
        assert!(matches!(walk(src, LIMITS), Err(WalkError::Scan { .. })));
    }

    #[test]
    fn deps_and_counts() {
        let w = walk("k: [1, *a]\n", LIMITS);
        assert!(w.is_err(), "undefined alias is an error");
    }
}
