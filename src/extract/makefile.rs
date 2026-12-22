//! Makefile → one unit per rule, a region per recipe line (arch §6.2).
//!
//! - Each recipe line, with its `\` continuations, runs in its own shell. With
//!   `.ONESHELL:` anywhere in the file the whole recipe is one region.
//! - What `make` replaces before the shell sees the line is replaced here too:
//!   `$$` is `$`, `$(VAR)` becomes `${VAR}`, and a function call
//!   (`$(call f,x)`) an unknown variable of the same length. A variable in
//!   front of a command that only silences it (`$(Q)git …`) is dropped.
//! - `define` blocks are recipes when a recipe runs them (`$(NAME)`,
//!   `$(call NAME,…)`) or when all their lines start like recipe lines. A
//!   block with rules in it (a template for `$(eval …)`) is read as a
//!   Makefile. Any other block is only text, and so is an exported one or one
//!   named like a help text. `make` expands a template twice, so `$$$$` is `$`.
//! - `$(shell …)` and `VAR != …` are units of their own.
//! - Conditionals (`ifeq`) are read like shell `if`s: both branches count.

use std::collections::HashSet;
use std::ops::Range;

use super::{Extracted, Lang, Region, Seg, SpanMap, Unit, yaml_shell_lang};

const MAX_DEFINE_DEPTH: usize = 8;

/// A line of the file without its line end.
#[derive(Clone, Copy)]
struct Line<'a> {
    start: usize,
    text: &'a str,
}

/// A logical line: physical lines `first..last`, joined by `\`.
#[derive(Clone, Copy)]
struct Logical {
    first: usize,
    last: usize,
}

struct Block<'a> {
    name: &'a str,
    /// `export define`: text for a program.
    exported: bool,
    /// Lines between `define` and `endef`.
    body: Range<usize>,
}

struct Make<'a> {
    src: &'a str,
    lines: Vec<Line<'a>>,
    prefix: char,
    oneshell: bool,
    lang: Lang,
    /// In a `define` block that is expanded twice.
    twice: bool,
    /// Names of variables that recipes run.
    run: HashSet<&'a str>,
    units: Vec<Unit>,
}

pub(super) fn extract(src: &str) -> Extracted {
    let mut m = Make {
        src,
        lines: lines(src),
        prefix: '\t',
        oneshell: false,
        lang: Lang::Sh,
        twice: false,
        run: HashSet::new(),
        units: Vec::new(),
    };
    m.settings();
    let all = 0..m.lines.len();
    m.read(all.clone(), 0, true);
    m.prefix = '\t';
    m.read(all, 0, false);
    m.shell_functions();
    Extracted {
        units: m.units,
        diags: Vec::new(),
    }
}

/// Bodies of `define` blocks: their `#` lines are no Makefile comments.
pub(crate) fn define_bodies(src: &str) -> Vec<Range<usize>> {
    let ls = lines(src);
    let mut out = Vec::new();
    let mut i = 0;
    while i < ls.len() {
        if let Some(b) = define_at(&ls, i, ls.len()) {
            // from the line end of `define`, so that offsets in it are inside
            if let Some(a) = ls.get(b.body.start) {
                let end = ls.get(b.body.end).map_or(src.len(), |z| z.start);
                out.push(a.start - 1..end);
            }
            i = b.body.end;
        }
        i += 1;
    }
    out
}

fn lines(src: &str) -> Vec<Line<'_>> {
    let mut start = 0;
    src.split_inclusive('\n')
        .map(|piece| {
            let l = Line {
                start,
                text: piece.trim_end_matches(['\n', '\r']),
            };
            start += piece.len();
            l
        })
        .collect()
}

/// The line ends in an odd number of backslashes.
fn continued(line: &str) -> bool {
    line.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1
}

/// First word of a directive line; a recipe line has none.
fn directive(line: &str) -> &str {
    let t = line.trim_start_matches(' ');
    let end = t
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(t.len());
    // `define: x` and `define = x` are a rule and a variable
    let rest = t[end..].trim_start();
    if rest.starts_with([':', '=']) || t[end..].starts_with(['.', '_', '/', '%']) {
        return "";
    }
    &t[..end]
}

/// The `define` that starts at line `i`.
fn define_at<'a>(ls: &[Line<'a>], i: usize, end: usize) -> Option<Block<'a>> {
    let words = |l: &'a str| {
        let mut w = l
            .split_whitespace()
            .skip_while(|w| matches!(*w, "override" | "export" | "unexport" | "private"));
        (w.next(), w.next())
    };
    let text = ls[i].text;
    if !text.contains("define") || text.starts_with('\t') {
        return None;
    }
    let (Some("define"), Some(name)) = words(text) else {
        return None;
    };
    if name.starts_with(['=', ':']) {
        return None;
    }
    let mut depth = 1;
    let mut j = i + 1;
    while j < end {
        match directive(ls[j].text) {
            _ if ls[j].text.starts_with('\t') => {}
            "define" => depth += 1,
            "endef" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }
    let end = name.find(['=', ':', '?', '+']).unwrap_or(name.len());
    Some(Block {
        name: &name[..end],
        exported: text.trim_start().starts_with("export"),
        body: i + 1..j,
    })
}

/// What a line outside recipes is.
enum Kind {
    /// `target: deps`, and where an inline recipe (`; cmd`) starts.
    Rule(Option<usize>),
    /// `VAR = value`: end of the name and start of the value.
    Assign(usize, usize),
    Other,
}

/// `$(…)` and `${…}` in `b`: opening bracket → closing bracket.
struct Pairs(Vec<(usize, usize)>);

impl Pairs {
    /// `twice`: `$$(…)` is a reference too, and `$$$$` a `$`.
    fn new(b: &[u8], twice: bool) -> Pairs {
        // Only the kind of bracket that opened a reference counts in it.
        let mut open: Vec<(usize, u8, usize)> = Vec::new();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'$' if twice && b[i..].starts_with(b"$$$$") => i += 3,
                b'$' if twice && matches!(b.get(i + 1..i + 3), Some(b"$(" | b"${")) => {}
                b'$' if b.get(i + 1) == Some(&b'$') => i += 1,
                b'$' if matches!(b.get(i + 1), Some(b'(' | b'{')) => {
                    open.push((i + 1, b[i + 1], 0));
                    i += 1;
                }
                c @ (b'(' | b'{') => {
                    if let Some(o) = open.last_mut().filter(|o| o.1 == c) {
                        o.2 += 1;
                    }
                }
                c @ (b')' | b'}') => {
                    let opener = if c == b')' { b'(' } else { b'{' };
                    if let Some(o) = open.last_mut().filter(|o| o.1 == opener) {
                        if o.2 > 0 {
                            o.2 -= 1;
                        } else {
                            out.push((o.0, i));
                            open.pop();
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
        out.sort_unstable();
        Pairs(out)
    }

    fn close(&self, open: usize) -> Option<usize> {
        let k = self.0.binary_search_by_key(&open, |p| p.0).ok()?;
        Some(self.0[k].1)
    }
}

fn kind(t: &str) -> Kind {
    let b = t.as_bytes();
    let pairs = Pairs::new(b, false);
    let mut colon = None;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'$' if matches!(b.get(i + 1), Some(b'(' | b'{')) => {
                i = pairs.close(i + 1).unwrap_or(b.len());
            }
            b'$' => i += 1,
            b'#' => break,
            b';' if colon.is_some() => return Kind::Rule(Some(i + 1)),
            b'=' => {
                if colon.is_some_and(|c| !t[c..i].bytes().all(|c| c == b':')) {
                    return Kind::Other; // `target: VAR = value`
                }
                let name = t[..i].trim_end_matches([':', '?', '+', '!']).trim_end();
                return Kind::Assign(name.len(), i + 1);
            }
            b':' if colon.is_none() => colon = Some(i),
            _ => {}
        }
        i += 1;
    }
    match colon {
        Some(_) => Kind::Rule(None),
        None => Kind::Other,
    }
}

/// `$(NAME)` or `$(call NAME,…)` at the start of `t`: its name.
fn reference(t: &str) -> Option<&str> {
    let r = t.strip_prefix("$(").or_else(|| t.strip_prefix("${"))?;
    let r = r.strip_prefix("call ").map_or(r, str::trim_start);
    let end = r.find([')', '}', ',', ' ', '$'])?;
    (end > 0 && !r[end..].starts_with(['$', ' '])).then(|| &r[..end])
}

/// Variables that only silence or announce a command.
fn is_quiet(name: &str) -> bool {
    let n = name.trim_start_matches("AM_").to_ascii_uppercase();
    matches!(
        n.as_str(),
        "Q" | "AT" | "V" | "HIDE" | "E" | "SILENT" | "ECHO_PREFIX"
    ) || n.starts_with("QUIET")
        || n.starts_with("V_")
}

/// `define` blocks that are printed.
fn is_text(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["help", "usage", "desc", "text", "banner", "message", "msg"]
        .iter()
        .any(|w| n.contains(w))
}

impl<'a> Make<'a> {
    /// `.ONESHELL:` and `SHELL`, which hold for the whole file.
    fn settings(&mut self) {
        let mut shells: Vec<Lang> = Vec::new();
        let mut more = false;
        for l in &self.lines {
            // `SHELL=x` in the middle of another variable's value
            if std::mem::replace(&mut more, continued(l.text)) {
                continue;
            }
            if l.text.starts_with(".ONESHELL") && l.text[9..].trim_start().starts_with(':') {
                self.oneshell = true;
            }
            let t = l.text.trim_start_matches(' ');
            let t = t.strip_prefix("export ").unwrap_or(t).trim_start();
            if let Some(v) = t.strip_prefix("SHELL")
                && let Some((op, v)) = v.split_once('=')
                && op.trim().chars().all(|c| matches!(c, ':' | '?'))
            {
                let v = v.split('#').next().unwrap_or(v);
                let v = v.trim().trim_matches(['"', '\'']);
                shells.push(match yaml_shell_lang(v) {
                    // `$(shell which bash)`
                    Lang::Other if v.starts_with('$') || v.contains("sh") => Lang::Sh,
                    l => l,
                });
            }
        }
        // One Makefile can set a shell per system: assume sh then.
        if let Some(first) = shells.first()
            && shells.iter().all(|l| l == first)
        {
            self.lang = *first;
        }
    }

    fn logical(&self, first: usize, end: usize) -> Logical {
        let mut last = first + 1;
        while last < end && continued(self.lines[last - 1].text) {
            last += 1;
        }
        Logical { first, last }
    }

    fn text(&self, l: Logical) -> (usize, &'a str) {
        let (a, z) = (self.lines[l.first], self.lines[l.last - 1]);
        (a.start, &self.src[a.start..z.start + z.text.len()])
    }

    /// Rules and variables of `range`. With `collect`, only note which
    /// variables recipes run.
    fn read(&mut self, range: Range<usize>, depth: usize, collect: bool) {
        let mut unit: Option<Unit> = None;
        let mut recipe: Vec<Logical> = Vec::new();
        let mut i = range.start;
        while i < range.end {
            let line = self.lines[i];
            if unit.is_some() && line.text.starts_with(self.prefix) {
                let l = self.logical(i, range.end);
                recipe.push(l);
                i = l.last;
                continue;
            }
            let t = line.text.trim();
            if t.is_empty() || t.starts_with('#') {
                i = self.logical(i, range.end).last.max(i + 1);
                continue;
            }
            if let Some(d) = define_at(&self.lines, i, range.end) {
                self.finish(unit.take(), &mut recipe, collect);
                self.define(&d, depth, collect);
                i = d.body.end + 1;
                continue;
            }
            let l = self.logical(i, range.end);
            i = l.last;
            if matches!(
                directive(line.text),
                "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif"
            ) {
                continue; // may stand inside a recipe
            }
            self.finish(unit.take(), &mut recipe, collect);
            let (start, text) = self.text(l);
            match kind(text) {
                Kind::Rule(inline) => {
                    let name = text.split(':').next().unwrap_or("").trim();
                    let mut u = Unit {
                        name: format!("rule {}", crate::analyze::cap(name, 80)),
                        regions: Vec::new(),
                    };
                    if let Some(at) = inline {
                        self.recipe_line(&mut u, start + at..start + text.len(), collect);
                    }
                    unit = Some(u);
                }
                Kind::Assign(name, value) => {
                    let (name, op) = (text[..name].trim(), &text[name..value]);
                    if name == ".RECIPEPREFIX" {
                        self.prefix = text[value..].trim_start().chars().next().unwrap_or('\t');
                    }
                    if op.trim_start().starts_with('!') && !collect {
                        let mut u = Unit {
                            name: format!("variable {}", crate::analyze::cap(name, 80)),
                            regions: Vec::new(),
                        };
                        self.recipe_line(&mut u, start + value..start + text.len(), false);
                        self.keep(u);
                    }
                }
                Kind::Other => {}
            }
        }
        self.finish(unit, &mut recipe, collect);
    }

    fn keep(&mut self, u: Unit) {
        if !u.regions.is_empty() {
            self.units.push(u);
        }
    }

    fn finish(&mut self, unit: Option<Unit>, recipe: &mut Vec<Logical>, collect: bool) {
        let recipe = std::mem::take(recipe);
        let Some(mut unit) = unit else { return };
        for l in &recipe {
            let (start, text) = self.text(*l);
            self.recipe_line(&mut unit, start..start + text.len(), collect);
        }
        if collect {
            return;
        }
        if self.oneshell && unit.regions.len() > 1 {
            // the lines are one script
            let mut all = unit.regions.remove(0);
            for r in unit.regions.drain(..) {
                all.text.push('\n');
                let base = all.text.len();
                all.text.push_str(&r.text);
                let (SpanMap::Segments(a), SpanMap::Segments(b)) = (&mut all.map, r.map) else {
                    continue;
                };
                a.extend(b.into_iter().map(|s| Seg {
                    reg: base + s.reg.start..base + s.reg.end,
                    ..s
                }));
            }
            unit.regions.push(all);
        }
        self.keep(unit);
    }

    fn define(&mut self, d: &Block<'a>, depth: usize, collect: bool) {
        if depth >= MAX_DEFINE_DEPTH
            || ((d.exported || is_text(d.name)) && !self.run.contains(d.name))
        {
            return;
        }
        let body = &self.lines[d.body.clone()];
        let code = || {
            body.iter()
                .map(|l| l.text)
                .filter(|t| !t.trim().is_empty() && !t.trim_start().starts_with('#'))
        };
        let tabbed = |t: &str| t.starts_with(self.prefix);
        let first_rule = code()
            .find(|t| !matches!(directive(t), "ifeq" | "ifneq" | "ifdef" | "ifndef"))
            .is_some_and(|t| !tabbed(t) && matches!(kind(t), Kind::Rule(_) | Kind::Assign(..)));
        let outer = self.twice;
        if first_rule && code().any(tabbed) {
            self.twice = true;
            self.read(d.body.clone(), depth + 1, collect);
            self.twice = outer;
            return;
        }
        // `X := y`, which no shell reads: settings for `$(eval …)`
        let setting = |t: &str| {
            let t = t.trim();
            matches!(kind(t), Kind::Assign(name, value)
                if !t[..name].contains(char::is_whitespace) && &t[name..value] != "=")
        };
        let recipe_like = code().next().is_some()
            && !code().any(setting)
            && code().all(|t| {
                tabbed(t)
                    || matches!(
                        directive(t),
                        "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif"
                    )
            });
        if !(recipe_like || self.run.contains(d.name)) {
            return;
        }
        let unit = Unit {
            name: format!("define {}", crate::analyze::cap(d.name, 80)),
            regions: Vec::new(),
        };
        let mut recipe = Vec::new();
        let mut i = d.body.start;
        while i < d.body.end {
            let l = self.logical(i, d.body.end);
            i = l.last;
            let t = self.lines[l.first].text;
            let conditional = matches!(
                directive(t),
                "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif"
            );
            if !conditional || t.starts_with(self.prefix) {
                recipe.push(l);
            }
        }
        self.twice = outer || code().any(|t| t.contains("$$$$"));
        self.finish(Some(unit), &mut recipe, collect);
        self.twice = outer;
    }

    /// One recipe line, `at` in the file, as a region of `unit`.
    fn recipe_line(&mut self, unit: &mut Unit, at: Range<usize>, collect: bool) {
        let b = self.src.as_bytes();
        let mut i = at.start;
        loop {
            // blanks, and `@-+` for make itself
            while i < at.end
                && (b[i].is_ascii_whitespace()
                    || matches!(b[i], b'@' | b'-' | b'+')
                    || (i == at.start && self.src[i..].starts_with(self.prefix)))
            {
                i += self.src[i..].chars().next().map_or(1, char::len_utf8);
            }
            let rest = &self.src[i..at.end];
            let Some(name) = reference(rest) else { break };
            let close = rest.find([')', '}']).map_or(rest.len(), |k| k + 1);
            let next = rest[close..].chars().next().unwrap_or(' ');
            // `$(Q)git …`, `$(QUIET_GEN) git …`
            if rest.starts_with("$(call") || !(next.is_ascii_alphabetic() || is_quiet(name)) {
                break;
            }
            i += close;
        }
        let text = &self.src[i..at.end];
        if collect {
            let mut starts = text.split(['\n', ';', '&', '|']).map(str::trim_start);
            self.run.extend(starts.by_ref().filter_map(reference));
            return;
        }
        if text.is_empty() || text.starts_with('#') {
            return;
        }
        self.push(unit, i..at.end, true);
    }

    fn push(&self, unit: &mut Unit, at: Range<usize>, recipe: bool) {
        let prefix = recipe.then_some(self.prefix);
        let (text, segs) = expand(self.src, at.clone(), prefix, self.lang, self.twice);
        let n = self.lines.partition_point(|l| l.start <= at.start);
        unit.regions.push(Region {
            lang: self.lang,
            text,
            map: SpanMap::Segments(segs),
            origin: format!("{} (line {n})", unit.name),
            approx: false,
            degraded: false,
            new_session: true,
        });
    }

    /// `$(shell …)` anywhere outside comments: each runs on its own.
    fn shell_functions(&mut self) {
        let mut i = 0;
        let mut found = Vec::new();
        while i < self.lines.len() {
            let l = self.logical(i, self.lines.len());
            i = l.last;
            let (start, text) = self.text(l);
            if !text.contains("(shell") && !text.contains("{shell")
                || text.trim_start().starts_with('#')
            {
                continue;
            }
            let pairs = Pairs::new(text.as_bytes(), false);
            let mut done = 0;
            for &(open, close) in &pairs.0 {
                if open < done || !text[open + 1..].starts_with("shell") {
                    continue;
                }
                let body = &text[open + 6..close];
                if body.starts_with(|c: char| c.is_whitespace()) {
                    // also `\` before the first line
                    let code = body.trim_start_matches(|c: char| c.is_whitespace() || c == '\\');
                    let lead = body.len() - code.len();
                    found.push(start + open + 6 + lead..start + close);
                    done = close;
                }
            }
        }
        for at in found {
            let mut u = Unit {
                name: "shell function".into(),
                regions: Vec::new(),
            };
            if !at.is_empty() {
                self.push(&mut u, at, false);
            }
            self.keep(u);
        }
    }
}

/// Text the shell gets for `src[at]`, with its map. `prefix`: the character
/// that `make` removes from the start of continued recipe lines. `twice`: see
/// `Pairs::new`.
fn expand(
    src: &str,
    at: Range<usize>,
    prefix: Option<char>,
    lang: Lang,
    twice: bool,
) -> (String, Vec<Seg>) {
    let t = &src[at.clone()];
    let b = t.as_bytes();
    let pairs = Pairs::new(b, twice);
    let mut out = String::with_capacity(t.len());
    let mut segs: Vec<Seg> = Vec::new();
    // text `new` for the bytes `from`; equal lengths map byte by byte
    let mut put = |out: &mut String, from: Range<usize>, new: &str| {
        if new.is_empty() {
            return;
        }
        let reg = out.len()..out.len() + new.len();
        out.push_str(new);
        let file = at.start + from.start..at.start + from.end;
        let direct = new.len() == from.len();
        match segs.last_mut() {
            Some(s) if direct && s.direct && s.file.end == file.start => {
                s.reg.end = reg.end;
                s.file.end = file.end;
            }
            _ => segs.push(Seg { reg, file, direct }),
        }
    };
    let mut i = 0;
    let mut from = 0;
    while i < b.len() {
        let step = match b[i] {
            b'$' => {
                put(&mut out, from..i, &t[from..i]);
                let four = twice && b[i..].starts_with(b"$$$$");
                // `$$(X)`, `$$@` in a template: the inner `$` starts it
                let inner = twice
                    && !four
                    && b.get(i + 1) == Some(&b'$')
                    && b.get(i + 2)
                        .is_some_and(|c| matches!(c, b'(' | b'{' | b'@' | b'<' | b'^' | b'*'));
                match b.get(i + 1) {
                    _ if four => {
                        put(&mut out, i..i + 4, "$");
                        4
                    }
                    _ if inner => 1,
                    Some(b'$') => {
                        put(&mut out, i..i + 2, "$");
                        2
                    }
                    Some(b'(' | b'{') => match pairs.close(i + 1) {
                        Some(close) => {
                            let name = &t[i + 2..close];
                            let plain = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
                            // values that make itself sets
                            let built_in = match name {
                                "MAKE" => Some("make"),
                                "RM" => Some("rm -f"),
                                _ => None,
                            };
                            let new = if let Some(v) = built_in {
                                v.to_string()
                            } else if !name.is_empty() && name.bytes().all(plain) {
                                format!("${{{name}}}")
                            } else {
                                // a function, `$(@D)`, `$(X:.c=.o)`: unknown
                                format!("${{{}}}", "_".repeat(name.len().max(1)))
                            };
                            put(&mut out, i..close + 1, &new);
                            close + 1 - i
                        }
                        None => {
                            put(&mut out, i..i + 1, "$");
                            1
                        }
                    },
                    // `$@`, `$<`, `$^`: unknown words
                    Some(c) if c.is_ascii_graphic() => {
                        put(&mut out, i..i + 2, "$_");
                        2
                    }
                    _ => 1,
                }
            }
            b'\\' if matches!(b.get(i + 1), Some(b'\n' | b'\r')) => {
                let nl = if b[i + 1] == b'\r' && b.get(i + 2) == Some(&b'\n') {
                    3
                } else {
                    2
                };
                put(&mut out, from..i, &t[from..i]);
                // sh joins the lines itself; other shells get a blank
                put(
                    &mut out,
                    i..i + nl,
                    if lang == Lang::Sh { "\\\n" } else { " " },
                );
                let skip = prefix
                    .filter(|p| t[i + nl..].starts_with(*p))
                    .map_or(0, char::len_utf8);
                nl + skip
            }
            _ => {
                i += 1;
                continue;
            }
        };
        i += step;
        from = i;
    }
    put(&mut out, from..b.len(), &t[from..]);
    (out, segs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(unit, text)` of every region; checks the span maps on the way.
    fn regions(src: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for u in extract(src).units {
            for r in &u.regions {
                let SpanMap::Segments(segs) = &r.map else {
                    unreachable!()
                };
                let mut pos = 0;
                for s in segs {
                    assert!(s.reg.start >= pos && s.reg.end <= r.text.len(), "{src}");
                    let (a, b) = (&r.text[s.reg.clone()], &src[s.file.clone()]);
                    if s.direct && !b.contains("$") {
                        assert_eq!(a, b, "{src}");
                    }
                    pos = s.reg.end;
                }
                out.push((u.name.clone(), r.text.clone()));
            }
        }
        out
    }

    fn texts(src: &str) -> Vec<String> {
        regions(src).into_iter().map(|(_, t)| t).collect()
    }

    #[test]
    fn recipes() {
        let src = "# git a\nall: dep ; git a\n\t@git b\n\n# x\n\t-@ git c # y\nifeq ($(X),1)\n\t+git d\nendif\nVAR = git e\n\tgit f\nb c::\n\tgit g\n";
        let want = [
            ("rule all", "git a"),
            ("rule all", "git b"),
            ("rule all", "git c # y"),
            ("rule all", "git d"),
            ("rule b c", "git g"),
        ];
        let want = want.map(|(u, t)| (u.to_string(), t.to_string()));
        assert_eq!(regions(src), want);
        assert_eq!(regions(&src.replace('\n', "\r\n")), want);
    }

    #[test]
    fn what_is_a_rule() {
        for t in [
            "X := a:b\n\tgit a",
            "X ::= a\n\tgit a",
            "X = a ; git b\n\tgit a",
            "a: X = 1 ; git b",
            "$(info a:b)\n\tgit a",
            "include a\n\tgit a",
            "a: b # ; git c",
            "\tgit a",
        ] {
            assert_eq!(texts(t), [""; 0], "{t}");
        }
        for t in [
            "$(A:.c=.o): b\n\tgit a",
            "%.o: %.c | d\n\tgit a",
            "a:;git a",
            "a\\:b : c;git a",
        ] {
            assert_eq!(texts(t), ["git a"], "{t}");
        }
    }

    #[test]
    fn make_expansions() {
        for (t, want) in [
            ("git $$(git x) $$$$", "git $(git x) $$"),
            ("$(GIT) -C ${DIR} log", "${GIT} -C ${DIR} log"),
            ("cat $(ROOT)/.git/HEAD", "cat ${ROOT}/.git/HEAD"),
            (
                "cp $< $@ $(@D) $(call f,a b)",
                "cp $_ $_ ${__} ${__________}",
            ),
            ("$(Q)git a", "git a"),
            ("@$(QUIET_GEN) -$(V)git a", "git a"),
            ("$(DIR)/git a", "${DIR}/git a"),
            ("$(RM) $(MAKE)", "rm -f make"),
            ("grep '[a-f]\\{4\\}$$' $(x", "grep '[a-f]\\{4\\}$' $(x"),
        ] {
            assert_eq!(texts(&format!("a:\n\t{t}\n")), [want], "{t}");
        }
    }

    #[test]
    fn continuations_keep_positions() {
        let src = "a:\n\t@cd $$d && \\\n\t  git a \\\n  $(X) é\n\tgit b\n";
        assert_eq!(texts(src), ["cd $d && \\\n  git a \\\n  ${X} é", "git b"]);
        let r = &extract(src).units[0].regions[0];
        for word in ["git a", "é", "cd"] {
            let at = r.text.find(word).unwrap();
            assert_eq!(&src[r.map.to_file_range(at..at + word.len())], word);
        }
    }

    #[test]
    fn oneshell_and_prefix() {
        let src = ".ONESHELL:\na:\n\tcd x\n\t@git $$a\nb:\n\tgit c\n";
        assert_eq!(texts(src), ["cd x\ngit $a", "git c"]);
        let src = "a:\n\tgit a\n.RECIPEPREFIX = >\nb:\n> git b\n>git c \\\n>  d\n\tgit e\n";
        assert_eq!(texts(src), ["git a", "git b", "git c \\\n  d"]);
    }

    #[test]
    fn shell_variable() {
        let lang = |v: &str| {
            let x = extract(&format!("SHELL {v}\na:\n\tgit a \\\n\tb\n"));
            let r = x.units.last().unwrap().regions.last().unwrap();
            (r.lang, r.text.clone())
        };
        assert_eq!(lang(":= /bin/bash").0, Lang::Sh);
        assert_eq!(lang("= $(shell which bash)").0, Lang::Sh);
        assert_eq!(lang(":= pwsh.exe"), (Lang::Pwsh, "git a  b".into()));
        assert_eq!(lang("= /usr/bin/python3").0, Lang::Other);
        assert_eq!(lang("= cmd\nSHELL = bash").0, Lang::Sh);
        assert_eq!(lang("= \"$(BASH)\"\nX = \\\n  SHELL=cmd").0, Lang::Sh);
    }

    #[test]
    fn define_blocks() {
        // run by a recipe
        let src = "define fetch\n# note\ngit a $(1)\n@git b\nendef\nx:\n\t$(call fetch,y)\n";
        assert_eq!(texts(src), ["git a ${1}", "git b", "${____________}"]);
        // lines like a recipe, used by another file
        assert_eq!(texts("define P/install\n\tgit a\nendef\n"), ["git a"]);
        // a template
        let src = "define T\n$(1): b\n\tgit a\nendef\n$(eval $(call T,x))\n";
        assert_eq!(
            regions(src),
            [("rule $(1)".to_string(), "git a".to_string())]
        );
        let src = "define T\n$(1): b\n\tgit $$(X) $$$$(git a $$$$x) $(2) $$@ $$y\nendef\n";
        assert_eq!(texts(src), ["git ${X} $(git a $x) ${2} $_ $y"]);
        // text
        for t in [
            "define HELP\n\tgit init\nendef\n",
            "define Helptext\nUse:\n\tgit init\nendef\n",
            "export define X\n\tgit init\nendef\n",
            "define D\n\tX := 1\n\tgit init\nendef\n",
            "define HELP\nrun git init first\nendef\nx:\n\t@echo \"$(HELP)\"\n",
            "define HELP =\ngit init\nendef\n",
            "define A\ndefine B\ngit b\nendef\ngit a\nendef\n",
        ] {
            assert!(texts(t).iter().all(|t| !t.contains("git")), "{t}");
        }
        let src = "a:\ndefine X\n# y\nendef\n# z\n";
        assert_eq!(define_bodies(src), vec![11..16]);
    }

    #[test]
    fn shell_functions() {
        let src = "V := $(shell git a $$x | sed 's/)//' )\n# $(shell git b)\nW != git c\nx: $(if $(shell git d),y)\n\techo ${shell git e} $$(shell git f)\n";
        assert_eq!(
            regions(src)
                .into_iter()
                .filter(|(u, _)| !u.starts_with("rule"))
                .map(|(_, t)| t)
                .collect::<Vec<_>>(),
            ["git c", "git a $x | sed 's/", "git d", "git e"]
        );
    }

    #[test]
    fn hostile_input_finishes() {
        for piece in [
            "$(",
            "${",
            "$(shell ",
            "a:\n\t$(",
            "define a\n",
            "\\\n",
            "a:;",
            "$$",
            "\t",
            "(",
            "é$",
        ] {
            regions(&piece.repeat(50_000));
        }
    }
}
