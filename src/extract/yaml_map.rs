//! YAML scalar → region text + segment map, re-derived from the source bytes
//! and checked against the parser's value (Spike 2, docs/spikes/02).
//! Ported from `spikes/yaml-events`, where it mapped 332,690/332,690 scalars.

use std::ops::Range;

use saphyr_parser::ScalarStyle;

use super::Seg;
use super::yaml::Scalar;

#[derive(Debug)]
pub(super) struct Mapped {
    pub text: String,
    pub segs: Vec<Seg>,
}

#[derive(Debug, PartialEq)]
pub(super) enum MapFail {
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

pub(super) fn map_scalar(src: &str, s: &Scalar) -> Result<Mapped, MapFail> {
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
pub(super) fn verify(src: &str, m: &Mapped) -> Result<(), String> {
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
