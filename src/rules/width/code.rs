//! The width rules on source code tokens; also used for PowerShell, whose
//! expressions look the same at this level.

use std::ops::Range;

use super::names::{Oid, oid_name, words};
use super::{Found, near};
use crate::analyze::{CodeToken as T, code_tokens};
use crate::classify::CodeLang;

/// Interpolations and SQL in strings are read this deep.
const DEPTH: usize = 3;

pub(super) struct Code<'a> {
    pub src: &'a str,
    /// Offset of `src` in the text the results refer to.
    base: usize,
    toks: Vec<T>,
    lang: CodeLang,
    pwsh: bool,
    depth: usize,
}

const LENGTH_CALLS: &[&str] = &[
    "len",
    "strlen",
    "length",
    "mb_strlen",
    "char_length",
    "octet_length",
];
const LENGTH_MEMBERS: &[&str] = &["length", "len", "size", "count", "bytesize"];
/// Calls and members that give the same ID back: `out.strip()`.
const SAME: &[&str] = &[
    "strip",
    "rstrip",
    "trim",
    "trimend",
    "trimstart",
    "trim_end",
    "chomp",
    "decode",
    "tostring",
    "to_string",
    "to_s",
    "as_str",
    "as_ref",
    "as_bytes",
    "lower",
    "tolower",
    "tolowercase",
    "downcase",
    "stdout",
    "value",
    "c_str",
    "unwrap",
];
const CASTS: &[&str] = &["str", "string", "bytes", "trim", "chomp"];
const CUT_MEMBERS: &[&str] = &["substring", "substr", "slice"];
const CUT_CALLS: &[&str] = &["substr", "substring", "mb_substr", "left", "slice"];

impl<'a> Code<'a> {
    pub fn new(lang: CodeLang, src: &'a str) -> Code<'a> {
        Code::at(lang, false, src, 0, 0)
    }

    /// PowerShell text without comments. Its strings and names are close to
    /// Python's; a backslash is no escape, but no string spans lines here.
    pub fn pwsh(src: &'a str) -> Code<'a> {
        Code::at(CodeLang::Python, true, src, 0, 0)
    }

    fn at(lang: CodeLang, pwsh: bool, src: &'a str, base: usize, depth: usize) -> Code<'a> {
        let mut toks = code_tokens(lang, src);
        if lang == CodeLang::Sql {
            drop_sql_comments(src, &mut toks);
        }
        Code {
            src,
            base,
            toks,
            lang,
            pwsh,
            depth,
        }
    }

    /// Code inside strings: `f"{sha[:40]}"`, `"$($sha.Substring(0, 40))"`.
    fn interpolated(&self) -> Vec<Code<'a>> {
        if self.depth >= DEPTH {
            return Vec::new();
        }
        let inner = |t: &T| match t {
            T::Str { inner, dynamic, .. } => {
                let text = &self.src[inner.clone()];
                (*dynamic || (self.pwsh && text.contains("$("))).then(|| {
                    let base = self.base + inner.start;
                    Code::at(self.lang, self.pwsh, text, base, self.depth + 1)
                })
            }
            _ => None,
        };
        self.toks.iter().filter_map(inner).collect()
    }

    fn word(&self, i: Option<usize>) -> Option<&'a str> {
        match self.toks.get(i?)? {
            T::Word(s) => Some(&self.src[s.clone()]),
            _ => None,
        }
    }

    fn lower(&self, i: Option<usize>) -> String {
        self.word(i).unwrap_or("").to_ascii_lowercase()
    }

    fn num(&self, i: Option<usize>) -> Option<&'a str> {
        match self.toks.get(i?)? {
            T::Num(s) => Some(&self.src[s.clone()]),
            _ => None,
        }
    }

    fn is(&self, i: Option<usize>, c: u8) -> bool {
        i.and_then(|i| self.toks.get(i))
            .is_some_and(|t| matches!(t, T::Punct(p, _) if *p == c))
    }

    fn span(&self, i: usize) -> Range<usize> {
        match &self.toks[i] {
            T::Word(s) | T::Num(s) | T::Str { span: s, .. } => s.clone(),
            T::Punct(_, at) => *at..*at + 1,
        }
    }

    /// The source between two tokens, both included.
    fn found(&self, from: usize, to: usize, weak: bool, what: String) -> Found {
        let span = self.span(from).start..self.span(to).end;
        Found {
            text: what,
            weak,
            range: self.base + span.start..self.base + span.end,
        }
    }

    fn text(&self, from: usize, to: usize) -> String {
        let t = &self.src[self.span(from).start..self.span(to).end];
        t.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Index of the bracket that opens the one at `close`.
    fn open(&self, close: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in (close.saturating_sub(200)..=close).rev() {
            if let T::Punct(c, _) = self.toks[i] {
                match c {
                    b')' | b']' | b'}' => depth += 1,
                    b'(' | b'[' | b'{' => {
                        depth = depth.checked_sub(1)?;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn close(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (i, tok) in self.toks.iter().enumerate().skip(open).take(200) {
            if let T::Punct(c, _) = tok {
                match *c {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => {
                        depth = depth.checked_sub(1)?;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    /// Before `.`, `->`, `::` or `?.` that ends at `i`: the end of the
    /// expression they are used on.
    fn before_access(&self, i: Option<usize>) -> Option<usize> {
        let i = i?;
        let start = match self.toks.get(i)? {
            T::Punct(b'.', _) => i,
            T::Punct(b'>', _) if self.is(i.checked_sub(1), b'-') => i - 1,
            T::Punct(b':', _) if self.is(i.checked_sub(1), b':') => i - 1,
            _ => return None,
        };
        let mut end = start.checked_sub(1)?;
        while matches!(self.toks[end], T::Punct(b'?' | b'!', _)) {
            end = end.checked_sub(1)?;
        }
        Some(end)
    }

    /// The name that says what the expression ending at token `end` is, and
    /// the expression's first token as far as it matters.
    fn name(&self, end: Option<usize>) -> Option<(String, usize)> {
        let mut end = end?;
        for _ in 0..8 {
            match self.toks.get(end)? {
                T::Word(s) => {
                    let w = &self.src[s.clone()];
                    let before = self.before_access(end.checked_sub(1));
                    match before {
                        Some(b) if SAME.contains(&w.to_ascii_lowercase().as_str()) => end = b,
                        _ => return Some((w.to_string(), end)),
                    }
                }
                T::Punct(b')', _) => {
                    let open = self.open(end)?;
                    let f = open.checked_sub(1);
                    let name = self.lower(f);
                    if let Some(b) = self.before_access(f.and_then(|f| f.checked_sub(1)))
                        && SAME.contains(&name.as_str())
                    {
                        end = b;
                    } else if name.is_empty() || CASTS.contains(&name.as_str()) {
                        end = end.checked_sub(1).filter(|e| *e > open)?;
                    } else {
                        return Some((self.word(f)?.to_string(), f?));
                    }
                }
                // `row["sha"]`, `shas[0]`
                T::Punct(b']', _) => {
                    let open = self.open(end)?;
                    if end == open + 2
                        && let T::Str { inner, .. } = &self.toks[open + 1]
                    {
                        return Some((self.src[inner.clone()].to_string(), open));
                    }
                    let (n, at) = self.name(open.checked_sub(1))?;
                    let one = n.strip_suffix('s').unwrap_or(&n).to_string();
                    return Some((one, at));
                }
                _ => return None,
            }
        }
        None
    }

    fn oid(&self, end: Option<usize>) -> Option<(Oid, usize)> {
        let (n, at) = self.name(end)?;
        Some((oid_name(&n)?, at))
    }

    // ------------------------------------------------------------ G3204

    pub fn lengths(&self, out: &mut Vec<Found>) {
        for i in 0..self.toks.len() {
            if self.num(Some(i)) != Some("40") {
                continue;
            }
            let hit = self.length_before(i).or_else(|| self.length_after(i));
            if let Some((oid, from, to)) = hit
                && !aware(self.src, self.span(i))
            {
                out.push(self.found(from, to, oid == Oid::Weak, self.text(from, to)));
            }
        }
        for c in self.interpolated() {
            c.lengths(out);
        }
    }

    /// `len(sha) == 40`, `sha.length !== 40`, `$sha.Length -eq 40`.
    fn length_before(&self, i: usize) -> Option<(Oid, usize, usize)> {
        let p = |k: usize| i.checked_sub(k);
        let end = if self.pwsh {
            let op = self.lower(p(1));
            if !matches!(op.as_str(), "eq" | "ne" | "gt" | "le") || !self.is(p(2), b'-') {
                return None;
            }
            p(3)?
        } else if self.is(p(1), b'=') {
            // `==`, `!=`, `===`, `!==`, `<=`; `>=` accepts longer IDs
            if self.is(p(2), b'=') {
                let three = self.is(p(3), b'=') || self.is(p(3), b'!');
                p(if three { 4 } else { 3 })?
            } else if self.is(p(2), b'!') || self.is(p(2), b'<') {
                p(3)?
            } else if self.lang == CodeLang::Sql && !self.is(p(2), b'>') {
                p(2)?
            } else {
                return None;
            }
        } else if self.is(p(1), b'>') && !self.is(p(2), b'=') && !self.is(p(2), b'-') {
            // `<>` in SQL
            if self.is(p(2), b'<') { p(3)? } else { p(2)? }
        } else if self.is(p(1), b',') && self.is(Some(i + 1), b')') {
            // `assertEqual(len(sha), 40)`
            let open = self.open(i + 1)?;
            let f = self.lower(open.checked_sub(1));
            if !f.contains("equal") {
                return None;
            }
            p(2)?
        } else {
            return None;
        };
        let (oid, from) = self.length_of(end)?;
        Some((oid, from, i))
    }

    /// `40 == len(sha)`, `40 != sha.length`.
    fn length_after(&self, i: usize) -> Option<(Oid, usize, usize)> {
        let n = |k: usize| Some(i + k);
        let start = if self.pwsh {
            let op = self.lower(n(2));
            (self.is(n(1), b'-') && matches!(op.as_str(), "eq" | "ne" | "lt" | "ge"))
                .then(|| i + 3)?
        } else if (self.is(n(1), b'=') || self.is(n(1), b'!')) && self.is(n(2), b'=') {
            i + if self.is(n(3), b'=') { 4 } else { 3 }
        } else if self.is(n(1), b'<') && !self.is(n(2), b'=') {
            i + 2
        } else {
            return None;
        };
        // to the end of `a.b(c).length()`
        let mut end = start;
        loop {
            match self.toks.get(end + 1) {
                Some(T::Punct(b'(' | b'[', _)) => end = self.close(end + 1)?,
                Some(T::Punct(b'.' | b'-' | b'>' | b':' | b'?', _))
                    if (1..=2).any(|k| self.word(Some(end + 1 + k)).is_some()) =>
                {
                    end += if self.word(Some(end + 2)).is_some() {
                        2
                    } else {
                        3
                    };
                }
                _ => break,
            }
        }
        let (oid, _) = self.length_of(end)?;
        Some((oid, i, end))
    }

    /// The expression ending at `end` is the length of an object ID.
    fn length_of(&self, end: usize) -> Option<(Oid, usize)> {
        let mut member = end;
        if self.is(Some(end), b')') {
            let open = self.open(end)?;
            let f = open.checked_sub(1)?;
            if end > open + 1 {
                let call = LENGTH_CALLS.contains(&self.lower(Some(f)).as_str());
                let (oid, _) = call.then(|| self.oid(Some(end - 1)))??;
                return Some((oid, f));
            }
            member = f;
        }
        if !LENGTH_MEMBERS.contains(&self.lower(Some(member)).as_str()) {
            return None;
        }
        self.oid(self.before_access(member.checked_sub(1)))
    }

    // ------------------------------------------------------------ G3206

    pub fn slices(&self, out: &mut Vec<Found>) {
        for i in 0..self.toks.len() {
            let Some(end) = self
                .num(Some(i))
                .filter(|n| matches!(*n, "40" | "38" | "39"))
            else {
                continue;
            };
            let Some((expr, last)) = self.cut(i, end) else {
                continue;
            };
            let oid = self
                .oid(Some(expr))
                .or_else(|| self.assigned(i).map(|(o, _)| (o, expr)));
            if let Some((oid, from)) = oid
                && !aware(self.src, self.span(i))
            {
                out.push(self.found(from, last, oid == Oid::Weak, self.text(from, last)));
            }
        }
        for c in self.interpolated() {
            c.slices(out);
        }
    }

    /// A cut to 40 digits, or of the 38 after the folder of a loose object,
    /// whose length or end is token `i`: (end of the expression, last token).
    fn cut(&self, i: usize, end: &str) -> Option<(usize, usize)> {
        let p = |k: usize| i.checked_sub(k);
        // first index, and whether the second number is a length
        let fits = |start: &str, length: bool| match (start, end) {
            ("0" | "", "40") => true,
            ("2", "38") => length,
            ("2", "40") => !length,
            _ => false,
        };
        if self.is(Some(i + 1), b']') {
            if self.is(p(1), b',') && self.lang == CodeLang::Ruby {
                return (self.is(p(3), b'[') && fits(self.num(p(2))?, true))
                    .then(|| p(4))?
                    .map(|e| (e, i + 1));
            }
            // `..=39`, `0..39` (Ruby, PowerShell: the last one is included)
            let dots = |k| self.is(p(k), b'.') && self.is(p(k + 1), b'.');
            let (sep, last_included) = if self.is(p(1), b':') {
                (2, false)
            } else if self.is(p(1), b'=') && dots(2) {
                (4, true)
            } else if dots(1) && self.is(p(3), b'.') {
                (4, false)
            } else if dots(1) {
                (3, self.pwsh || self.lang == CodeLang::Ruby)
            } else {
                return None;
            };
            if last_included != (end == "39") {
                return None;
            }
            let start = self.num(p(sep)).unwrap_or("");
            let open = p(if start.is_empty() { sep } else { sep + 1 })?;
            let good = if last_included {
                matches!(start, "0" | "" | "2")
            } else {
                fits(start, false)
            };
            return (self.is(Some(open), b'[') && good)
                .then(|| open.checked_sub(1))?
                .map(|e| (e, i + 1));
        }
        if !self.is(Some(i + 1), b')') || !self.is(p(1), b',') {
            return None;
        }
        let first = self.num(p(2));
        let f = self.lower(p(4));
        if let Some(start) = first
            && self.is(p(3), b'(')
            && CUT_MEMBERS.contains(&f.as_str())
            && let Some(e) = self.before_access(p(5))
        {
            // `substr` takes a length, and so does .NET's `Substring`
            let length = f == "substr" || self.pwsh || self.lang == CodeLang::CSharp;
            return fits(start, length).then_some((e, i + 1));
        }
        // `substr($sha, 0, 40)`, `LEFT(sha, 40)`
        let open = self.open(i + 1)?;
        let f = self.lower(open.checked_sub(1));
        if !CUT_CALLS.contains(&f.as_str()) || self.before_access(open.checked_sub(2)).is_some() {
            return None;
        }
        let e = match first {
            Some(s) if self.is(p(3), b',') => {
                let s = if s == "1" { "0" } else { s };
                (f != "left" && fits(s, true)).then(|| p(4))??
            }
            _ => (f == "left" && end == "40").then(|| p(2))??,
        };
        (e > open).then_some((e, i + 1))
    }

    /// `sha = line[:40]`: the name the value at `i` is assigned to.
    fn assigned(&self, i: usize) -> Option<(Oid, usize)> {
        let line = line_start(self.src, self.span(i).start);
        let mut k = i;
        while let Some(j) = k.checked_sub(1) {
            if self.span(j).start < line {
                return None;
            }
            match self.toks[j] {
                T::Punct(b')' | b']' | b'}', _) => {
                    k = self.open(j)?;
                    continue;
                }
                T::Punct(b'=', _) => {
                    let mut t = j.checked_sub(1)?;
                    if self.is(Some(t), b':') {
                        t = t.checked_sub(1)?;
                    }
                    let comparison = matches!(self.toks[t], T::Punct(..));
                    return (!comparison).then(|| self.oid(Some(t)))?;
                }
                // an open bracket other than the slice's own
                T::Punct(b'(' | b'{' | b';', _) if j + 3 < i => return None,
                _ => {}
            }
            k = j;
        }
        None
    }

    // ------------------------------------------------------------ G3205

    pub fn storage(&self, out: &mut Vec<Found>) {
        if self.lang == CodeLang::Sql {
            return self.sql(out);
        }
        for i in 0..self.toks.len() {
            if let T::Str { inner, .. } = &self.toks[i] {
                self.storage_in_string(i, inner, out);
                continue;
            }
            let Some(n) = self.num(Some(i)) else { continue };
            let Some((from, to, binary)) = self.width(i, n) else {
                continue;
            };
            let oid = if self.lang == CodeLang::C {
                self.c_array(from, to)
            } else {
                self.declared(from, to)
            };
            if let Some(oid) = oid
                && !beside_sha256(self.src, self.span(i))
            {
                let mut f = self.found(from, to, oid == Oid::Weak, self.text(from, to));
                f.binary(binary);
                out.push(f);
            }
        }
    }

    /// SQL in a string, or a width in a struct tag (`gorm:"size:40"`), whose
    /// column is the field.
    fn storage_in_string(&self, i: usize, inner: &Range<usize>, out: &mut Vec<Found>) {
        let text = &self.src[inner.clone()];
        if self.depth >= DEPTH || !(text.contains("40") || text.contains("(20)")) {
            return;
        }
        let before = out.len();
        let base = self.base + inner.start;
        Code::at(CodeLang::Sql, false, text, base, self.depth + 1).sql(out);
        if out.len() > before || !matches!(self.lang, CodeLang::Go) {
            return;
        }
        let lower = text.to_ascii_lowercase();
        let width = ["char(40)", "size:40", "binary(20)"]
            .iter()
            .find_map(|w| lower.find(w).map(|at| (at, *w)))
            .filter(|(at, w)| {
                !lower
                    .as_bytes()
                    .get(at + w.len())
                    .is_some_and(u8::is_ascii_digit)
            });
        let Some((at, w)) = width else { return };
        // the field name starts the line
        let line = line_start(self.src, self.span(i).start);
        let field = (0..i).find(|k| self.span(*k).start >= line);
        if let Some((oid, _)) = self.oid(field) {
            let mut f = Found {
                text: w.to_string(),
                weak: oid == Oid::Weak,
                range: base + at..base + at + w.len(),
            };
            f.binary(w.starts_with("binary"));
            out.push(f);
        }
    }

    /// A width of 40 characters or 20 bytes at number `i`: (first token,
    /// last token, bytes).
    fn width(&self, i: usize, n: &str) -> Option<(usize, usize, bool)> {
        let p = |k: usize| i.checked_sub(k);
        let next = |c| self.is(Some(i + 1), c);
        if n == "40" {
            let w = self.lower(p(2));
            let ends = next(b')') || next(b',');
            if self.is(p(1), b'(') && ends {
                let char_type = matches!(
                    w.as_str(),
                    "char" | "varchar" | "nchar" | "nvarchar" | "varchar2" | "string" | "unicode"
                );
                let limit = matches!(w.as_str(), "maxlength" | "hasmaxlength" | "stringlength");
                if char_type || limit {
                    return Some((p(2)?, i, false));
                }
            }
            // `$table->char('sha', 40)`
            if self.is(p(1), b',')
                && ends
                && self.is(p(3), b'(')
                && matches!(&self.toks[p(2)?], T::Str { inner, .. }
                    if oid_name(&self.src[inner.clone()]).is_some())
                && matches!(self.lower(p(4)).as_str(), "char" | "string" | "varchar")
            {
                return Some((p(4)?, i, false));
            }
            // `max_length=40`, `limit: 40`, `:limit => 40`
            let key = if self.is(p(1), b'>') && self.is(p(2), b'=') {
                p(3)?
            } else if self.is(p(1), b'=') || self.is(p(1), b':') {
                p(2)?
            } else {
                usize::MAX
            };
            if key != usize::MAX {
                let k = self.lower(Some(key));
                let max = matches!(k.as_str(), "max_length" | "maxlength");
                let len = matches!(k.as_str(), "limit" | "length" | "size");
                return ((max || len) && self.is_schema(i)).then_some((key, i, false));
            }
        }
        // `char sha[41]`
        if self.lang == CodeLang::C
            && matches!(n, "40" | "41")
            && self.is(p(1), b'[')
            && next(b']')
            && self.lower(p(3)) == "char"
        {
            return Some((p(3)?, i + 1, false));
        }
        if n != "20" || !next(b']') {
            let bytes = matches!(
                self.lower(p(2)).as_str(),
                "binary" | "varbinary" | "largebinary"
            );
            return (n == "20" && next(b')') && self.is(p(1), b'(') && bytes).then_some((
                p(2)?,
                i,
                true,
            ));
        }
        let byte = |w: &str| matches!(w, "byte" | "uint8" | "uint8_t" | "u8" | "char" | "uchar");
        // `[20]byte`; `byte[20]`, `uint8_t sha[20]`; `[u8; 20]`
        if self.is(p(1), b'[') {
            if self.lang == CodeLang::Go {
                return byte(&self.lower(Some(i + 2))).then_some((p(1)?, i + 2, true));
            }
            return (2..=3)
                .find(|k| byte(&self.lower(p(*k))))
                .and_then(|k| Some((p(k)?, i + 1, true)));
        }
        (self.is(p(1), b';') && byte(&self.lower(p(2))) && self.is(p(3), b'[')).then_some((
            p(3)?,
            i + 1,
            true,
        ))
    }

    /// `limit: 40` is a page size unless the line declares a column.
    fn is_schema(&self, i: usize) -> bool {
        let at = self.span(i).start;
        let start = line_start(self.src, at);
        let end = self.src[at..].find('\n').map_or(self.src.len(), |k| at + k);
        words(&self.src[start..end]).iter().any(|w| {
            matches!(
                w.as_str(),
                "column" | "field" | "char" | "varchar" | "charfield" | "string" | "binary"
            )
        })
    }

    /// The declaration around tokens `from..=to` names an object ID. Reads
    /// back to its start, past what is in brackets of its own, and on to the
    /// end of the line. An annotation belongs to the next line.
    fn declared(&self, from: usize, to: usize) -> Option<Oid> {
        let mut best = None;
        let mut take = |i: usize| {
            let oid = match &self.toks[i] {
                T::Word(s) => oid_name(&self.src[s.clone()]),
                T::Str { inner, .. } => oid_name(&self.src[inner.clone()]),
                _ => None,
            };
            if best != Some(Oid::Strong) && oid.is_some() {
                best = oid;
            }
        };
        let line_of = |i: usize| line_start(self.src, self.span(i).start);
        // `char sha[41]`, `$table->char('sha', 40)`
        (from..=to).for_each(&mut take);
        let (mut k, mut outer) = (from, 0);
        while let Some(j) = k.checked_sub(1) {
            let newline = line_of(j) != line_of(k);
            match self.toks[j] {
                T::Punct(b')' | b']', _) if !newline => match self.open(j) {
                    Some(o) => {
                        k = o;
                        continue;
                    }
                    None => break,
                },
                T::Punct(b'(', _) if outer < 3 => outer += 1,
                // `sha: { type: STRING(40) }`
                T::Punct(b'{', _) if self.is(j.checked_sub(1), b':') => {
                    if let Some(name) = j.checked_sub(2) {
                        take(name);
                    }
                    break;
                }
                T::Punct(b',', _) if outer < 2 => {}
                T::Punct(b';' | b'{' | b'}' | b',', _) => break,
                _ if newline => break,
                _ => take(j),
            }
            k = j;
        }
        let mut line = line_of(to);
        let mut annotation = self.annotation(line);
        for j in to + 1..self.toks.len() {
            if line_of(j) != line {
                if !annotation {
                    break;
                }
                line = line_of(j);
                annotation = self.annotation(line);
            }
            if matches!(self.toks[j], T::Punct(b';' | b'{', _)) {
                break;
            }
            take(j);
        }
        best
    }

    /// `unsigned char oid[20]`: only the array's own name counts, not the
    /// function or the other parameters. A `hash` next to a hash context is
    /// the output of the SHA-1 code itself.
    fn c_array(&self, from: usize, to: usize) -> Option<Oid> {
        let oid = (from..=to).find_map(|i| oid_name(self.word(Some(i))?))?;
        let context = |t: &str| {
            words(t)
                .iter()
                .any(|w| matches!(w.as_str(), "ctx" | "context"))
        };
        let own = oid == Oid::Weak && near(self.src, self.span(from), 0, context);
        (!own).then_some(oid)
    }

    fn annotation(&self, line: usize) -> bool {
        let text = self.src[line..].trim_start();
        text.starts_with('@') || (self.lang == CodeLang::CSharp && text.starts_with('['))
    }

    /// `commit_sha CHAR(40)`: the word before the type is the column.
    fn sql(&self, out: &mut Vec<Found>) {
        for i in 0..self.toks.len() {
            if let T::Str { inner, .. } = &self.toks[i]
                && self.depth < DEPTH
            {
                let base = self.base + inner.start;
                let text = &self.src[inner.clone()];
                Code::at(CodeLang::Sql, false, text, base, self.depth + 1).sql(out);
            }
            let binary = self.num(Some(i)) == Some("20");
            if !(binary || self.num(Some(i)) == Some("40"))
                || !self.is(i.checked_sub(1), b'(')
                || !self.is(Some(i + 1), b')')
            {
                continue;
            }
            let Some(mut ty) = i.checked_sub(2) else {
                continue;
            };
            if self.lower(Some(ty)) == "varying" {
                let Some(t) = ty.checked_sub(1) else { continue };
                ty = t;
            }
            let t = self.lower(Some(ty));
            let fits = match t.as_str() {
                "binary" | "varbinary" => true,
                "char" | "varchar" | "nchar" | "nvarchar" | "character" | "varchar2"
                | "fixedstring" => !binary,
                _ => false,
            };
            if !fits {
                continue;
            }
            // `ALTER COLUMN sha TYPE varchar(40)`, `CAST(sha AS CHAR(40))`
            let mut col = ty.checked_sub(1);
            while matches!(self.lower(col).as_str(), "type" | "data" | "set" | "as") {
                col = col.and_then(|c| c.checked_sub(1));
            }
            let Some(c) = col else { continue };
            let name = match &self.toks[c] {
                T::Word(s) => &self.src[s.clone()],
                T::Str { inner, .. } => &self.src[inner.clone()],
                _ => continue,
            };
            if let Some(oid) = oid_name(name)
                && !beside_sha256(self.src, self.span(i))
            {
                let mut f = self.found(ty, i + 1, oid == Oid::Weak, self.text(ty, i + 1));
                f.binary(binary);
                out.push(f);
            }
        }
    }

    // ------------------------------------------------------------ G3207

    /// SHA-1 over a `blob <size>\0` header.
    pub fn hashing(&self, out: &mut Vec<Found>) {
        for i in 0..self.toks.len() {
            let T::Str { span, inner, .. } = &self.toks[i] else {
                continue;
            };
            let text = &self.src[inner.clone()];
            // the NUL may be a string of its own: `'blob ' + n + '\0'`
            let line = around(self.src, span.clone(), 1);
            if !is_header(text, &self.src[line]) {
                continue;
            }
            if near(self.src, span.clone(), 10, hashes_sha1)
                && !near(self.src, span.clone(), 10, |t| {
                    t.to_ascii_lowercase()
                        .replace(['-', '_'], "")
                        .contains("sha256")
                })
            {
                out.push(self.found(i, i, false, String::new()));
            }
        }
    }
}

/// The text computes a SHA-1 hash, and does not only name the format (as
/// `format.SHA1` does in a test with a ready header).
fn hashes_sha1(text: &str) -> bool {
    const CALLS: &[&str] = &[
        "(", "::", "]", "'", "\"", ".new", ".sum", ".create", ".hash", ".hex", ".digest", ".get",
        ".base64", "init", "update", "managed", "crypto", "ctx",
    ];
    let t = text.to_ascii_lowercase().replace(['-', '_'], "");
    t.match_indices("sha1")
        .any(|(i, w)| CALLS.iter().any(|c| t[i + w.len()..].starts_with(c)))
}

/// How sources write the NUL byte that ends an object header.
const NULS: &[&str] = &[
    "\\0", "\\x00", "\\u0000", "\\u{0}", "`0", "chr(0)", "[char]0",
];

/// `blob %d\0`, `blob ` with a NUL close by, or `%s %d\0`.
pub(super) fn is_header(text: &str, line: &str) -> bool {
    let nul = |t: &str| NULS.iter().any(|n| t.contains(n));
    if ["blob ", "tree ", "commit ", "tag "]
        .iter()
        .any(|k| text.starts_with(k))
    {
        // not `tree view of …`: only a size may follow
        let size = text[text.find(' ').unwrap_or(0) + 1..].trim_start();
        let size_like = size.is_empty()
            || size.starts_with(|c: char| c.is_ascii_digit() || "%{$#\\\"".contains(c));
        return size_like && (nul(text) || (size.is_empty() && nul(line)));
    }
    // a type and a size, both filled in
    let slot = |s: &str| s.starts_with('%') || (s.starts_with(['{', '$', '#']) && s.len() > 1);
    let head = NULS.iter().find_map(|n| text.strip_suffix(n));
    head.and_then(|h| h.split_once(' '))
        .is_some_and(|(a, b)| slot(a) && slot(b) && !b.contains(' '))
}

pub(super) fn line_start(src: &str, at: usize) -> usize {
    src[..at].rfind('\n').map_or(0, |k| k + 1)
}

/// The lines of `span`, and `lines` more on both sides.
pub(super) fn around(src: &str, span: Range<usize>, lines: usize) -> Range<usize> {
    let mut start = line_start(src, span.start);
    for _ in 0..lines {
        start = start.checked_sub(1).map_or(0, |s| line_start(src, s));
    }
    let mut end = span.end;
    for _ in 0..=lines {
        end = src[end..].find('\n').map_or(src.len(), |k| end + k + 1);
    }
    start..end
}

/// The code close by knows 64-digit IDs.
pub(super) fn aware(src: &str, span: Range<usize>) -> bool {
    near(src, span, 3, |t| {
        let lower = t.to_ascii_lowercase();
        let b = lower.as_bytes();
        let alone = |i: usize| {
            !i.checked_sub(1)
                .is_some_and(|p| b[p].is_ascii_alphanumeric() || b[p] == b'_')
                && !b.get(i + 2).is_some_and(|c| c.is_ascii_alphanumeric())
        };
        lower.match_indices("64").any(|(i, _)| alone(i))
            || lower.replace(['-', '_'], "").contains("sha256")
    })
}

/// A column for SHA-256 next to this one: a pair of checksums, or a schema
/// that is ready.
fn beside_sha256(src: &str, span: Range<usize>) -> bool {
    near(src, span, 1, |t| {
        t.to_ascii_lowercase()
            .replace(['-', '_'], "")
            .contains("sha256")
    })
}

/// `-- comment`, which the tokenizer does not know.
fn drop_sql_comments(src: &str, toks: &mut Vec<T>) {
    let mut until = 0;
    let mut dash = None;
    let mut from = Vec::new();
    for t in toks.iter() {
        if let T::Punct(b'-', at) = t {
            if *at >= until && dash == Some(at.wrapping_sub(1)) {
                until = src[*at..].find('\n').map_or(src.len(), |k| at + k);
                from.push(at - 1..until);
            }
            dash = Some(*at);
        }
    }
    toks.retain(|t| {
        let at = match t {
            T::Word(s) | T::Num(s) | T::Str { span: s, .. } => s.start,
            T::Punct(_, at) => *at,
        };
        !from.iter().any(|r| r.contains(&at))
    });
}
