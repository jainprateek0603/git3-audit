//! Quote-aware lexical fallback (arch §6.3): splits on whitespace and
//! `; & | ( )` and newlines outside quotes, understands `'…'`, `"…"`, `\`,
//! `$( … )` and backticks, `#` comments and `< > >>` redirects. Every
//! command it yields is `degraded`.

use std::ops::Range;

use super::{CommandCall, Redirect, Word, cap};

const DECLARATIONS: &[&str] = &["export", "declare", "typeset", "readonly", "local"];

#[derive(Default)]
struct Tok {
    start: usize,
    end: usize,
    text: String,
    dynamic: bool,
    started: bool,
}

/// Commands and redirects in `text[range]`; spans are offsets into `text`.
pub(super) fn commands(text: &str, range: Range<usize>) -> (Vec<CommandCall>, Vec<Redirect>) {
    let b = text.as_bytes();
    let mut cmds = Vec::new();
    let mut redirects = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut tok = Tok::default();
    let mut pending_redirect: Option<String> = None;
    let mut i = range.start;
    let end = range.end.min(b.len());

    macro_rules! finish_word {
        () => {
            if tok.started {
                let w = Word {
                    text: (!tok.dynamic).then(|| std::mem::take(&mut tok.text)),
                    raw: cap(&text[tok.start..tok.end], 256),
                    span: tok.start..tok.end,
                };
                match pending_redirect.take() {
                    Some(op) => redirects.push(Redirect {
                        op,
                        target: w,
                        degraded: true,
                    }),
                    None => words.push(w),
                }
            }
            tok = Tok::default();
        };
    }
    macro_rules! finish_cmd {
        () => {
            finish_word!();
            pending_redirect = None;
            if let Some(c) = build(std::mem::take(&mut words)) {
                cmds.push(c);
            }
        };
    }

    while i < end {
        let c = b[i];
        // start a token lazily
        let begin = |tok: &mut Tok, at: usize| {
            if !tok.started {
                tok.started = true;
                tok.start = at;
            }
        };
        match c {
            b' ' | b'\t' | b'\r' => {
                finish_word!();
                i += 1;
            }
            b'\n' | b';' | b'&' | b'|' | b'(' | b')' => {
                finish_cmd!();
                i += 1;
            }
            b'#' if !tok.started => {
                while i < end && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'>' | b'<' => {
                // `2>` : the fd digits are not a word
                if tok.started && !tok.dynamic && tok.text.bytes().all(|d| d.is_ascii_digit()) {
                    tok = Tok::default();
                } else {
                    finish_word!();
                }
                let mut op = String::from(c as char);
                i += 1;
                while i < end && matches!(b[i], b'>' | b'&' | b'|') {
                    op.push(b[i] as char);
                    i += 1;
                }
                pending_redirect = Some(op);
            }
            b'\\' => {
                begin(&mut tok, i);
                if i + 1 < end && b[i + 1] == b'\n' {
                    i += 2; // line continuation
                    if tok.text.is_empty() && !tok.dynamic {
                        tok.started = false;
                    }
                    continue;
                }
                let ch = next_char(text, i + 1, end);
                tok.text.push_str(ch);
                i += 1 + ch.len();
                tok.end = i;
            }
            b'\'' => {
                begin(&mut tok, i);
                let close = text[i + 1..end].find('\'').map_or(end, |k| i + 1 + k);
                tok.text.push_str(&text[i + 1..close]);
                i = (close + 1).min(end);
                tok.end = i;
            }
            b'"' => {
                begin(&mut tok, i);
                i += 1;
                while i < end && b[i] != b'"' {
                    match b[i] {
                        b'\\' if i + 1 < end && matches!(b[i + 1], b'"' | b'\\' | b'$' | b'`') => {
                            tok.text.push(b[i + 1] as char);
                            i += 2;
                        }
                        b'$' | b'`' => {
                            tok.dynamic = true;
                            i = skip_expansion(b, i, end);
                        }
                        _ => {
                            let ch = next_char(text, i, end);
                            tok.text.push_str(ch);
                            i += ch.len();
                        }
                    }
                }
                i = (i + 1).min(end);
                tok.end = i;
            }
            b'$' | b'`' => {
                begin(&mut tok, i);
                tok.dynamic = true;
                i = skip_expansion(b, i, end);
                tok.end = i;
            }
            _ => {
                begin(&mut tok, i);
                let ch = next_char(text, i, end);
                tok.text.push_str(ch);
                i += ch.len();
                tok.end = i;
            }
        }
    }
    // final flush (no reset needed)
    if tok.started {
        let w = Word {
            text: (!tok.dynamic).then_some(tok.text),
            raw: cap(&text[tok.start..tok.end], 256),
            span: tok.start..tok.end,
        };
        match pending_redirect {
            Some(op) => redirects.push(Redirect {
                op,
                target: w,
                degraded: true,
            }),
            None => words.push(w),
        }
    }
    cmds.extend(build(words));
    (cmds, redirects)
}

fn next_char(text: &str, i: usize, end: usize) -> &str {
    if i >= end {
        return "";
    }
    let len = text[i..].chars().next().map_or(1, char::len_utf8);
    &text[i..(i + len).min(end)]
}

/// Past `$name`, `${…}`, `$(…)`, `$((…))` or a backtick string starting at `i`.
fn skip_expansion(b: &[u8], i: usize, end: usize) -> usize {
    if b[i] == b'`' {
        let mut j = i + 1;
        while j < end && b[j] != b'`' {
            j += if b[j] == b'\\' { 2 } else { 1 };
        }
        return (j + 1).min(end);
    }
    let j = i + 1;
    match b.get(j) {
        Some(b'(') | Some(b'{') => {
            let (open, close) = if b[j] == b'(' {
                (b'(', b')')
            } else {
                (b'{', b'}')
            };
            let mut depth = 0usize;
            let mut k = j;
            let mut quote: Option<u8> = None;
            while k < end {
                let c = b[k];
                match quote {
                    Some(q) if c == q => quote = None,
                    Some(_) => {}
                    None if c == b'\'' || c == b'"' => quote = Some(c),
                    None if c == open => depth += 1,
                    None if c == close => {
                        depth -= 1;
                        if depth == 0 {
                            return k + 1;
                        }
                    }
                    None => {}
                }
                k += 1;
            }
            end
        }
        Some(c) if c.is_ascii_alphanumeric() || *c == b'_' => {
            let mut k = j;
            while k < end && (b[k].is_ascii_alphanumeric() || b[k] == b'_') {
                k += 1;
            }
            k
        }
        Some(_) => (j + 1).min(end), // $?, $@, $1 …
        None => j,
    }
}

fn is_name(s: &str) -> bool {
    let mut it = s.bytes();
    it.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && it.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Split leading `NAME=value` words into env; declarations keep assignments in env.
fn build(words: Vec<Word>) -> Option<CommandCall> {
    let declaration = words
        .first()
        .and_then(|w| w.text.as_deref())
        .is_some_and(|t| DECLARATIONS.contains(&t));
    let mut env = Vec::new();
    let mut argv = Vec::new();
    for w in words {
        let assign = w
            .raw
            .split_once('=')
            .filter(|(k, _)| is_name(k))
            .map(|(k, _)| k.to_string());
        match assign {
            Some(k) if argv.is_empty() || declaration => {
                let value = w.text.as_ref().map(|t| t[k.len() + 1..].to_string());
                let vstart = w.span.start + k.len() + 1;
                env.push((
                    k,
                    Word {
                        text: value,
                        raw: w.raw[w.raw.find('=').map_or(0, |p| p + 1)..].to_string(),
                        span: vstart.min(w.span.end)..w.span.end,
                    },
                ));
            }
            _ => argv.push(w),
        }
    }
    if argv.is_empty() {
        return None; // bare assignment: not exported, no command
    }
    let span = argv
        .first()
        .map(|w| w.span.start)
        .into_iter()
        .chain(env.first().map(|(_, w)| w.span.start))
        .min()
        .unwrap_or(0)..argv.last().map_or(0, |w| w.span.end);
    Some(CommandCall {
        env,
        argv,
        span,
        degraded: true,
        nested: false,
        scopes: Vec::new(),
        declaration,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(c: &CommandCall) -> Vec<String> {
        c.argv
            .iter()
            .map(|w| w.text.clone().unwrap_or_else(|| format!("<{}>", w.raw)))
            .collect()
    }

    #[test]
    fn splits_quotes_and_separators() {
        let t = "A=1 git -c 'core.x=a b' commit -m \"msg; x\" && echo $(git rev-parse HEAD) | tee o # c\nexport GIT_DIR=.git";
        let (cmds, red) = commands(t, 0..t.len());
        assert_eq!(cmds.len(), 4);
        assert_eq!(
            argv(&cmds[0]),
            ["git", "-c", "core.x=a b", "commit", "-m", "msg; x"]
        );
        assert_eq!(cmds[0].env[0].0, "A");
        assert_eq!(argv(&cmds[1]), ["echo", "<$(git rev-parse HEAD)>"]);
        assert_eq!(argv(&cmds[2]), ["tee", "o"]);
        assert!(cmds[3].declaration);
        assert_eq!(cmds[3].env[0].0, "GIT_DIR");
        assert_eq!(cmds[3].env[0].1.text.as_deref(), Some(".git"));
        assert!(red.is_empty());
        assert!(cmds.iter().all(|c| c.degraded));
        assert_eq!(&t[cmds[0].argv[2].span.clone()], "'core.x=a b'");
    }

    #[test]
    fn redirects_and_fd_prefixes() {
        let t = "cat <.git/HEAD 2>>err.log >out";
        let (cmds, red) = commands(t, 0..t.len());
        assert_eq!(argv(&cmds[0]), ["cat"]);
        let r: Vec<_> = red
            .iter()
            .map(|r| (r.op.as_str(), r.target.display()))
            .collect();
        assert_eq!(r, [("<", ".git/HEAD"), (">>", "err.log"), (">", "out")]);
    }

    #[test]
    fn unterminated_quote_does_not_panic() {
        let t = "git commit -m \"oops\ngit push $(";
        let (cmds, _) = commands(t, 0..t.len());
        assert_eq!(cmds.len(), 1);
        let t = "echo é\\";
        let _ = commands(t, 0..t.len());
    }
}
