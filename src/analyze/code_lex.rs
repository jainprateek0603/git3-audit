//! Tokenizer for source code: string literals, identifiers and punctuation,
//! with comments skipped and regex literals kept as one token. One lexer for all languages,
//! with per-language rules for quotes, prefixes and interpolation.

use super::Span;
use crate::classify::CodeLang;

/// Longest string that spans lines without triple quotes. Longer means a
/// stray apostrophe was read as an opening quote.
const MAX_MULTILINE: usize = 4096;
/// Longest regex literal, and longest search for a Rust raw string's end.
const MAX_REGEX: usize = 1024;
const MAX_RAW: usize = 4096;

#[derive(Debug)]
pub(super) enum Tok {
    Str(Lit),
    /// `/…/` regex literal (JavaScript, Groovy, Ruby, Perl), slashes included.
    Regex(Span),
    Ident(Span),
    Punct(u8, usize),
}

#[derive(Debug)]
pub(super) struct Lit {
    /// Including quotes and prefix.
    pub span: Span,
    /// Between the quotes.
    pub inner: Span,
    /// Value with simple escapes resolved.
    pub text: String,
    /// Has an interpolation (`${x}`, `#{x}`, f-string `{x}`).
    pub dynamic: bool,
    /// `text` is byte-for-byte the source between the quotes.
    pub verbatim: bool,
    pub backtick: bool,
}

pub(super) fn tokenize(lang: CodeLang, src: &str) -> Vec<Tok> {
    tokenize_with(lang, src, &mut Vec::new())
}

/// [`tokenize`], and where the comments are.
pub(super) fn tokenize_with(lang: CodeLang, src: &str, comments: &mut Vec<Span>) -> Vec<Tok> {
    use CodeLang::*;
    let b = src.as_bytes();
    let hash = matches!(lang, Python | Ruby | Perl | Php);
    let slash = !matches!(lang, Python | Ruby | Perl);
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        // where a string starts here: (start, quote offset, prefix)
        let mut quoted = None;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        } else if (hash && c == b'#') || (slash && b[i..].starts_with(b"//")) {
            let start = i;
            i = b[i..]
                .iter()
                .position(|x| *x == b'\n')
                .map_or(b.len(), |k| i + k);
            comments.push(start..i);
            continue;
        } else if slash && b[i..].starts_with(b"/*") {
            let start = i;
            i = src[i + 2..].find("*/").map_or(b.len(), |k| i + k + 4);
            comments.push(start..i);
            continue;
        } else if c == b'/'
            && matches!(lang, JavaScript | Groovy | Ruby | Perl)
            && regex_position(&out, src)
            && let Some(end) = regex_end(b, i)
        {
            out.push(Tok::Regex(i..end));
            i = end;
            continue;
        } else if matches!(c, b'"' | b'\'' | b'`') {
            quoted = Some((i, ""));
        } else if lang == CSharp && c == b'@' && b.get(i + 1) == Some(&b'"') {
            quoted = Some((i + 1, "@"));
        } else if is_ident(c) {
            let end = b[i..]
                .iter()
                .position(|c| !is_ident(*c) && !c.is_ascii_digit())
                .map_or(b.len(), |k| i + k);
            let id = &src[i..end];
            if is_prefix(lang, id, b.get(end)) {
                quoted = Some((end, id));
            } else {
                out.push(Tok::Ident(i..end));
                i = end;
                continue;
            }
        }
        let Some((q, prefix)) = quoted else {
            out.push(Tok::Punct(c, i));
            i += 1;
            continue;
        };
        match string(lang, src, i, q, prefix) {
            Some(l) => {
                i = l.span.end;
                out.push(Tok::Str(l));
            }
            None => i = q + 1,
        }
    }
    out
}

fn is_ident(c: u8) -> bool {
    c == b'_' || c == b'$' || c.is_ascii_alphabetic() || c >= 0x80
}

/// `r""`, `f''`, `rb""`, `r#""#`, `$""`, `L""`.
fn is_prefix(lang: CodeLang, id: &str, next: Option<&u8>) -> bool {
    use CodeLang::*;
    let quote = matches!(next, Some(b'"' | b'\''));
    match lang {
        Python => quote && id.len() <= 2 && id.bytes().all(|c| b"rRbBuUfFtT".contains(&c)),
        Rust => {
            (quote && matches!(id, "r" | "b" | "br" | "c" | "cr"))
                || (next == Some(&b'#') && matches!(id, "r" | "br" | "cr"))
        }
        CSharp => quote && id == "$",
        C => quote && matches!(id, "L" | "u8" | "u" | "U"),
        _ => false,
    }
}

/// A `/` here starts a regex, not a division.
fn regex_position(toks: &[Tok], src: &str) -> bool {
    match toks.last() {
        None => true,
        Some(Tok::Punct(p, _)) => !matches!(p, b')' | b']' | b'}'),
        Some(Tok::Ident(s)) => matches!(&src[s.clone()], "return" | "if" | "when" | "and" | "or"),
        Some(Tok::Str(_) | Tok::Regex(_)) => false,
    }
}

fn regex_end(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut class = false;
    while i < b.len().min(start + MAX_REGEX) {
        match b[i] {
            b'\n' => return None,
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Offset just past the `}` matching the `{` at `open`.
pub(super) fn close_brace(b: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, c) in b.iter().enumerate().skip(open).take(MAX_MULTILINE) {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(k + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// String whose quote (or first `#`) is at `q`; `start` includes the prefix.
/// `None`: not a string (lifetime, stray apostrophe, unterminated).
fn string(lang: CodeLang, src: &str, start: usize, q: usize, prefix: &str) -> Option<Lit> {
    use CodeLang::*;
    let b = src.as_bytes();
    if lang == Rust && prefix.ends_with('r') {
        let hashes = b[q..].iter().take_while(|c| **c == b'#').count();
        if b.get(q + hashes) != Some(&b'"') {
            return None;
        }
        let from = q + hashes + 1;
        let end = (from..b.len().min(from + MAX_RAW)).find(|k| {
            b[*k] == b'"'
                && b.len() > k + hashes
                && b[k + 1..k + 1 + hashes].iter().all(|c| *c == b'#')
        })?;
        return Some(lit(src, start..end + 1 + hashes, from..end, false, true));
    }
    let quote = b[q];
    // characters, not strings
    if quote == b'\'' && matches!(lang, Rust | C | Go | Jvm | CSharp) {
        let body = q + if b.get(q + 1) == Some(&b'\\') { 3 } else { 2 };
        let end = (body..(body + 9).min(b.len())).find(|k| b[*k] == b'\'')?;
        // `<'a>(x: &'a …`: a lifetime, no quote right after one character
        let one = src[q + 1..end].chars().count() == 1 || b[q + 1] == b'\\';
        return one.then(|| lit(src, start..end + 1, q + 1..end, false, true));
    }
    if quote == b'`' && !matches!(lang, JavaScript | Go | Ruby | Perl | Php) {
        return None;
    }
    let py_raw = lang == Python && prefix.contains(['r', 'R']);
    let raw = prefix == "@" || (quote == b'`' && lang == Go) || py_raw;
    let formatted = lang == Python && prefix.contains(['f', 'F', 't', 'T']);
    let triple = matches!(lang, Python | Groovy | Jvm | CSharp)
        && b[q..].starts_with(&[quote, quote, quote]);
    let from = q + if triple { 3 } else { 1 };
    let multiline =
        triple || quote == b'`' || prefix == "@" || matches!(lang, Ruby | Perl | Php | Rust);
    // offset of the interpolation's `{`, or of `$name` itself
    let interpolation = |k: usize| -> Option<usize> {
        let next = b.get(k + 1).copied().unwrap_or(0);
        let name = next == b'_' || next.is_ascii_alphabetic();
        match (lang, b[k]) {
            (Python, b'{') if formatted && next != b'{' => Some(k),
            (CSharp, b'{') if prefix == "$" => Some(k),
            (JavaScript, b'$') if quote == b'`' && next == b'{' => Some(k + 1),
            (Ruby, b'#') if quote != b'\'' && next == b'{' => Some(k + 1),
            (Perl | Php | Groovy | Jvm, b'$') if quote != b'\'' && next == b'{' => Some(k + 1),
            (Perl | Php | Groovy | Jvm, b'$') if quote != b'\'' && name => Some(k),
            _ => None,
        }
    };
    let mut dynamic = false;
    let mut i = from;
    while i < b.len() {
        if let Some(o) = interpolation(i) {
            dynamic = true;
            if b[o] == b'{'
                && let Some(end) = close_brace(b, o)
            {
                i = end;
                continue;
            }
        }
        match b[i] {
            b'\\' if !raw || py_raw => i += 1,
            b'\n' if !multiline => return None,
            c if c == quote && b[i..].starts_with(&b[q..from]) => {
                let end = i + (from - q);
                let mut l = lit(src, start..end, from..i, dynamic, raw);
                l.backtick = quote == b'`';
                return Some(l);
            }
            _ => {}
        }
        i += 1;
        if multiline && !triple && i - from > MAX_MULTILINE {
            return None;
        }
    }
    None
}

fn lit(src: &str, span: Span, inner: Span, dynamic: bool, raw: bool) -> Lit {
    let body = &src[inner.clone()];
    let verbatim = raw || !body.contains('\\');
    let mut text = String::with_capacity(body.len());
    if verbatim {
        text.push_str(body);
    } else {
        let mut it = body.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                text.push(c);
                continue;
            }
            match it.next() {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some('\n') | None => {}
                Some(o) => text.push(o),
            }
        }
    }
    Lit {
        span,
        inner,
        text,
        dynamic,
        verbatim,
        backtick: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CodeLang::*;

    fn strings(lang: CodeLang, t: &str) -> Vec<String> {
        tokenize(lang, t)
            .into_iter()
            .filter_map(|t| match t {
                Tok::Str(l) => Some(l.text),
                _ => None,
            })
            .collect()
    }

    /// Nothing before `"END"` may swallow or split it.
    #[test]
    fn stays_in_sync() {
        for (l, t) in [
            (
                Rust,
                "fn f<'a>(x: &'a str) { let c = '\"'; r#\"a\"b\"#; b'x'; ",
            ),
            (JavaScript, "const r = /['\"]/g; let d = a / b; // it's\n"),
            (JavaScript, "x = `${a ? `b` : '}'}`; /* don't */ "),
            (Python, "'''it's'''; r'\\''; f\"{x['a']}\"; # don't\n"),
            (Go, "x := 'a'; y := `\"`; "),
            (C, "char c = '\\''; "),
            (Jvm, "String s = \"\"\"\n it's \"x\"\n\"\"\"; "),
            (CSharp, "var p = @\"c:\\\"; var q = $\"{x}\"; "),
            (Groovy, "x = 'it\\'s'; "),
        ] {
            let t = format!("{t}\"END\"");
            assert_eq!(
                strings(l, &t).last().map(String::as_str),
                Some("END"),
                "{t}"
            );
        }
    }

    #[test]
    fn values_and_flags() {
        assert_eq!(strings(Python, r#""a\n\"b\"" r"\d" "#), ["a\n\"b\"", "\\d"]);
        let t = "`a ${b}` 'x'";
        let l: Vec<_> = tokenize(JavaScript, t)
            .into_iter()
            .filter_map(|t| match t {
                Tok::Str(l) => Some((l.dynamic, l.backtick, l.span)),
                _ => None,
            })
            .collect();
        assert_eq!(l, [(true, true, 0..8), (false, false, 9..12)]);
    }
}
