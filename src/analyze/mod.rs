//! Analysis: regions → facts (`CommandCall`, `GitCall`, `FileAccess`) and
//! execution units → events with pins and cwd tracking (arch §6.3).
//!
//! Shell goes through tree-sitter-bash with a quote-aware lexical fallback
//! for statements the grammar cannot read. PowerShell has its own reader
//! (`pwsh`), cmd uses the lexer only (marked degraded). Source code goes
//! through a string and bracket tokenizer (`code`).
//! All spans are byte ranges in the region's text; `Region::map` turns them
//! into file offsets.

use std::ops::Range;

use crate::extract::{Lang, Region, Unit};

mod access;
mod code;
mod code_lex;
mod events;
mod git;
mod lex;
pub mod paths;
mod pwsh;
mod sh;

pub use access::{AccessMode, AccessVia, FileAccess, program};
pub use events::{ConfigScope, Cwd, Event, EventAt, Pins, unit_events};
pub use git::{ConfigPair, GitCall, GitGlobals, Via, norm_key};
pub use paths::PathExpr;
pub(crate) use pwsh::text_parts as pwsh_text;

/// Byte range in a region's text.
pub type Span = Range<usize>;

/// A shell word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// Value after quote removal; `None` when it depends on an expansion.
    pub text: Option<String>,
    /// Source text (capped at 256 bytes: deep nesting would make copies O(n²)).
    pub raw: String,
    pub span: Span,
}

impl Word {
    pub fn is(&self, s: &str) -> bool {
        self.text.as_deref() == Some(s)
    }

    /// Static text, or the raw source with outer quotes removed.
    pub fn display(&self) -> &str {
        match &self.text {
            Some(t) => t,
            None => self.raw.trim_matches(['"', '\'']),
        }
    }
}

/// One simple command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandCall {
    /// `A=b cmd` prefixes.
    pub env: Vec<(String, Word)>,
    pub argv: Vec<Word>,
    pub span: Span,
    /// Read by the lexical fallback or under a parse error (confidence −1).
    pub degraded: bool,
    /// From a nested script (`sh -c '…'`, `eval`, heredoc fed to a shell).
    pub nested: bool,
    /// Enclosing subshell scopes, outermost first (`( … )`, `$( … )`, `sh -c`).
    /// `cd` inside a scope does not leak out of it.
    pub scopes: Vec<u32>,
    /// `export`/`declare`/`readonly`/`local` statement (argv[0] is the keyword).
    pub declaration: bool,
}

/// How well the region was read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParseQuality {
    /// ERROR/MISSING nodes.
    pub errors: usize,
    /// Parse hit the time budget; the region was lexed instead.
    pub cancelled: bool,
    /// Commands read by the lexical fallback.
    pub lexed: usize,
}

/// Facts of one region.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub commands: Vec<CommandCall>,
    pub git_calls: Vec<GitCall>,
    pub accesses: Vec<FileAccess>,
    /// Right-hand operands of `[[ x =~ re ]]`, and regexes in PowerShell
    /// (patterns, for G32xx).
    pub matches: Vec<Word>,
    pub quality: ParseQuality,
}

/// Facts of one execution unit: per region (same order) plus events.
#[derive(Debug, Clone, Default)]
pub struct UnitFacts {
    pub regions: Vec<Facts>,
    pub events: Vec<EventAt>,
}

/// A string or regex literal in source code, for literal rules (G32xx).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLiteral {
    /// The whole literal, quotes included.
    pub span: Span,
    /// Value (escapes resolved for strings; source text for regexes).
    pub text: String,
    /// Offset of `text[0]` in the source when `text` is byte-for-byte the
    /// source; `None` when escapes changed it (report `span` instead).
    pub base: Option<usize>,
}

/// String and regex literals of source code in `lang`, in order.
pub fn code_literals(lang: crate::classify::CodeLang, src: &str) -> Vec<CodeLiteral> {
    code_lex::tokenize(lang, src)
        .into_iter()
        .filter_map(|t| match t {
            code_lex::Tok::Str(l) => Some(CodeLiteral {
                base: l.verbatim.then_some(l.inner.start),
                span: l.span,
                text: l.text,
            }),
            code_lex::Tok::Regex(s) => Some(CodeLiteral {
                text: src[s.clone()].to_string(),
                base: Some(s.start),
                span: s,
            }),
            _ => None,
        })
        .collect()
}

/// A token of source code, for rules about expressions (G3204 to G3207).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CodeToken {
    Word(Span),
    /// Decimal digits.
    Num(Span),
    Str {
        span: Span,
        /// Between the quotes.
        inner: Span,
        /// Has an interpolation.
        dynamic: bool,
    },
    Punct(u8, usize),
}

/// Tokens of source code in `lang`, without comments and regexes.
pub(crate) fn code_tokens(lang: crate::classify::CodeLang, src: &str) -> Vec<CodeToken> {
    let mut out: Vec<CodeToken> = Vec::new();
    for t in code_lex::tokenize(lang, src) {
        let token = match t {
            code_lex::Tok::Str(l) => CodeToken::Str {
                span: l.span,
                inner: l.inner,
                dynamic: l.dynamic,
            },
            code_lex::Tok::Regex(_) => continue,
            code_lex::Tok::Ident(s) => CodeToken::Word(s),
            code_lex::Tok::Punct(c, i) if c.is_ascii_digit() => {
                if let Some(CodeToken::Num(n)) = out.last_mut()
                    && n.end == i
                {
                    n.end += 1;
                    continue;
                }
                CodeToken::Num(i..i + 1)
            }
            code_lex::Tok::Punct(c, i) => CodeToken::Punct(c, i),
        };
        out.push(token);
    }
    out
}

/// Strings, regex literals and comments of source code in `lang`.
pub(crate) fn code_opaque(lang: crate::classify::CodeLang, src: &str) -> Vec<Span> {
    let mut out = Vec::new();
    for t in code_lex::tokenize_with(lang, src, &mut out) {
        if let code_lex::Tok::Str(code_lex::Lit { span, .. }) | code_lex::Tok::Regex(span) = t {
            out.push(span);
        }
    }
    out
}

/// Analyse one region.
pub fn analyze_region(region: &Region) -> Facts {
    let (commands, redirects, tests, quality) = match region.lang {
        Lang::Sh => sh::commands(&region.text),
        Lang::Pwsh => return pwsh_facts(region),
        // Lexer only; whole region degraded.
        Lang::Cmd => {
            let (cmds, redirects) = lex::commands(&region.text, 0..region.text.len());
            let quality = ParseQuality {
                lexed: cmds.len(),
                ..ParseQuality::default()
            };
            (cmds, redirects, Vec::new(), quality)
        }
        Lang::Code(l) => return code::facts(l, &region.text),
        Lang::GitConfig | Lang::Other => return Facts::default(),
    };
    let degraded_region = region.degraded || region.approx;
    let mut facts = Facts {
        quality,
        ..Facts::default()
    };
    for (i, c) in commands.iter().enumerate() {
        if let Some(mut g) = git::git_call(c, i) {
            g.degraded |= degraded_region;
            facts.git_calls.push(g);
        }
        facts.accesses.extend(access::from_command(c));
    }
    facts
        .accesses
        .extend(redirects.into_iter().filter_map(access::from_redirect));
    for t in tests {
        if t.op == "=~" {
            facts.matches.push(t.target);
        } else {
            facts.accesses.extend(access::from_test(t));
        }
    }
    facts.accesses.sort_by_key(|a| a.span.start);
    facts.commands = commands;
    facts
}

fn pwsh_facts(region: &Region) -> Facts {
    let out = pwsh::analyze(&region.text);
    let mut facts = Facts {
        accesses: out.accesses,
        matches: out.matches,
        quality: out.quality,
        ..Facts::default()
    };
    for (i, c) in out.commands.iter().enumerate() {
        if let Some(mut g) = git::git_call(c, i) {
            g.degraded |= region.degraded || region.approx;
            facts.git_calls.push(g);
        }
    }
    facts.accesses.sort_by_key(|a| a.span.start);
    facts.commands = out.commands;
    facts
}

/// Analyse every region of a unit, then derive its events.
pub fn analyze_unit(unit: &Unit) -> UnitFacts {
    let regions: Vec<Facts> = unit.regions.iter().map(analyze_region).collect();
    let events = unit_events(unit, &regions);
    UnitFacts { regions, events }
}

/// Redirect seen in a region (`2>>log`, `<in`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Redirect {
    pub op: String,
    pub target: Word,
    pub degraded: bool,
}

/// `[ -f x ]`, `[[ -d x ]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestOp {
    pub op: String,
    pub target: Word,
    pub degraded: bool,
}

/// Cut `s` to at most `max` bytes on a char boundary.
pub(crate) fn cap(s: &str, max: usize) -> String {
    let mut cut = s.len().min(max);
    while !s.is_char_boundary(cut) {
        cut -= 1; // `floor_char_boundary` is 1.91+; MSRV is 1.90
    }
    s[..cut].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::SpanMap;

    fn region(lang: Lang, text: &str) -> Region {
        Region {
            lang,
            text: text.into(),
            map: SpanMap::identity(0),
            origin: String::new(),
            approx: false,
            degraded: false,
            new_session: true,
        }
    }

    #[test]
    fn shell_region_facts() {
        let f = analyze_region(&region(
            Lang::Sh,
            "git init repo\ncat .git/HEAD > out.txt\n[ -f \"$GIT_DIR/MERGE_HEAD\" ] && sudo git -C repo whatchanged\n",
        ));
        let subs: Vec<_> = f
            .git_calls
            .iter()
            .map(|g| g.sub_text().unwrap_or("?"))
            .collect();
        assert_eq!(subs, ["init", "whatchanged"]);
        let acc: Vec<_> = f
            .accesses
            .iter()
            .map(|a| (a.mode, a.path.git_rel.as_deref()))
            .collect();
        assert_eq!(
            acc,
            [
                (AccessMode::Read, Some("HEAD")),
                (AccessMode::Write, None),
                (AccessMode::Exists, Some("MERGE_HEAD")),
            ]
        );
        assert_eq!(f.quality, ParseQuality::default());
    }

    #[test]
    fn cmd_is_lexed_and_degraded() {
        let f = analyze_region(&region(Lang::Cmd, "git init x & type .git\\HEAD\n"));
        assert_eq!(f.git_calls.len(), 1);
        assert!(f.git_calls[0].degraded);
        assert_eq!(f.quality.lexed, 2);
    }

    #[test]
    fn other_languages_have_no_shell_facts() {
        assert_eq!(
            analyze_region(&region(Lang::Other, "git init")),
            Facts::default()
        );
    }
}
