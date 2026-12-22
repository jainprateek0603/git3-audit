//! Text from the scanned repository, made safe to print (threats T6 and T8):
//! file names and file contents reach terminals and CI logs, where some byte
//! sequences are commands.

use std::fmt::Write as _;

/// Control characters except tab, line separators, and characters that are
/// invisible or change the text direction.
fn hidden(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// `s` on one line, with hidden characters written as `\u{…}`.
pub fn one_line(s: &str) -> String {
    escape(s, hidden)
}

/// `one_line` that also writes the characters `also` as `\u{…}`.
pub(super) fn escape(s: &str, also: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if hidden(c) || also(c) {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// Text for stderr that no CI runner takes for a command. GitHub's runner
/// reads both output streams: `::name::` counts at the start of a line (after
/// white space), and the old form `##[name]` counts anywhere. Line breaks in
/// `s` stay; use [`one_line`] on parts that must not have any.
pub fn log(s: &str) -> String {
    let lines: Vec<String> = s
        .split('\n')
        .map(|l| {
            let l = one_line(l.strip_suffix('\r').unwrap_or(l)).replace("##[", "#\\u{23}[");
            let text = l.trim_start();
            if let Some(rest) = text.strip_prefix("::") {
                format!("{}\\u{{3a}}:{rest}", &l[..l.len() - text.len()])
            } else {
                l
            }
        })
        .collect();
    lines.join("\n")
}

/// The same JSON document without `##[` in its text. It can only occur inside
/// a string, where `\u0023` is `#`.
pub fn json(s: &str) -> String {
    s.replace("##[", "#\\u0023[")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_shows_hidden_characters() {
        assert_eq!(
            one_line("a\nb\r\u{1b}[31m\tc\u{202e}\u{feff}é"),
            "a\\u{a}b\\u{d}\\u{1b}[31m\tc\\u{202e}\\u{feff}é"
        );
    }

    #[test]
    fn log_lines_are_not_commands() {
        assert_eq!(
            log("a: ::x::\n  ::error::y\r\n\u{200b}::error::z\nb ##[error]c ###[group]"),
            "a: ::x::\n  \\u{3a}:error::y\n\\u{200b}::error::z\nb #\\u{23}[error]c ##\\u{23}[group]"
        );
    }

    #[test]
    fn json_keeps_its_value() {
        let v = serde_json::json!({"a": "##[error]x ###[ \\##["});
        let s = json(&v.to_string());
        assert!(!s.contains("##["));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&s).unwrap(), v);
    }
}
