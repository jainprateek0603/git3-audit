//! Markdown from repository text (threat T7). A file name or a snippet must
//! not add links, images, HTML, mentions or table cells to the step summary.
//!
//! Text goes into code spans, where Markdown and GitHub's own filters
//! (autolinks, `@name`, `#1`, `:emoji:`) do nothing. The two characters that
//! can end a span or a table cell are written as `\u{…}`; backslash escapes
//! are not used because their meaning differs between cells and code.

use super::text;

/// `s` as a code span, safe inside a table cell.
pub fn code(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let s = text::escape(s, |c| matches!(c, '`' | '|'));
    format!("`{}`", s.replace('\t', " "))
}

/// A message with `code` in backticks. Outside of them, words of plain
/// characters stay text and everything else becomes code.
pub fn message(s: &str) -> String {
    // Neighbouring pieces of code are joined: two spans in a row would meet
    // in a double backtick.
    let mut pieces: Vec<(bool, String)> = Vec::new();
    let mut push = |is_code: bool, text: &str| match pieces.last_mut() {
        Some((c, t)) if *c == is_code => t.push_str(text),
        _ if text.is_empty() => {}
        _ => pieces.push((is_code, text.into())),
    };
    for (i, part) in s.split('`').enumerate() {
        if i % 2 == 1 {
            push(true, part);
            continue;
        }
        for word in part.split_inclusive(char::is_whitespace) {
            let bare = word.trim_end();
            push(!plain(bare), bare);
            if bare.len() < word.len() {
                push(false, " ");
            }
        }
    }
    pieces
        .iter()
        .map(|(is_code, t)| if *is_code { code(t) } else { t.clone() })
        .collect()
}

/// A word that Markdown and GitHub show as it is.
fn plain(word: &str) -> bool {
    let inner = word.trim_end_matches([':', ';', ',', '.', ')']);
    !inner.contains(':')
        && !word.to_ascii_lowercase().contains("www.")
        && text::one_line(word) == word
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || !c.is_ascii() || ".,;:'\"()-/=%?".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_spans_cannot_be_left() {
        assert_eq!(code("a b.sh"), "`a b.sh`");
        assert_eq!(code("a`|\n<b>\\"), "`a\\u{60}\\u{7c}\\u{a}<b>\\`");
        assert_eq!(code(""), "");
    }

    #[test]
    fn messages_keep_their_code() {
        assert_eq!(
            message("runs in `a b` (`x=y`) without it; Git 3.0: no."),
            "runs in `a b` (`x=y`) without it; Git 3.0: no."
        );
    }

    #[test]
    fn markup_outside_code_becomes_code() {
        for (s, want) in [
            ("x ![i](http://e/p.png) y", "x `![i](http://e/p.png)` y"),
            ("see www.e.com or a@b.c", "see `www.e.com` or `a@b.c`"),
            ("#1 @me :+1: :tada:", "`#1` `@me` `:+1:` `:tada:`"),
            ("a <img src=x> b", "a `<img` `src=x>` b"),
            ("a | b", "a `\\u{7c}` b"),
            // A backtick in repository text swaps text and code.
            ("in `d`<b>`x` z", "in `d<b>x` z"),
            ("in `d` [a](b)", "in `d` `[a](b)`"),
            ("a\nb", "a b"),
            ("``", ""),
        ] {
            assert_eq!(message(s), want);
        }
    }
}
