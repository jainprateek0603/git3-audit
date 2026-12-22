//! PowerShell regions (arch §6.3): a hand-written reader for the parts that
//! matter here, not a full parser.
//!
//! - PowerShell has two modes. A statement that starts with a name, `&` or `.`
//!   is a command whose words need no quotes; one that starts with a quote,
//!   `$`, `(`, `[` or a number is an expression, where a string is only a
//!   value. Blocks, `( … )` and `$( … )` hold statements again, also inside
//!   `"…"` and `@"…"@`.
//! - Commands become [`CommandCall`]s, so the git rules work unchanged.
//!   `Set-Location` is passed on as `cd`, `Remove-Item` as `rm` and
//!   `$env:X = 'v'` as `export X=v`.
//! - File cmdlets and `[IO.File]` calls become file accesses (`CMDLETS`).
//! - A variable stands for its value where a path, a pattern or the program
//!   is needed, if every assignment before that point gives the same value.
//!   Parameters have none: callers set them.
//! - One pass, bounded depth. Text it cannot read (a string without an end,
//!   too much nesting) goes to the lexer as a whole.

use std::collections::HashMap;

use super::access::{self, AccessMode, AccessVia, FileAccess};
use super::paths::{PathExpr, git_rel};
use super::{CommandCall, ParseQuality, Span, Word, cap, lex, sh};

/// Nested statements (`{ … }`, `( … )`, `$( … )`, `a = b = …`).
const MAX_DEPTH: usize = 72;
const MAX_TYPE: usize = 512;

#[derive(Default)]
pub(super) struct Out {
    pub commands: Vec<CommandCall>,
    pub accesses: Vec<FileAccess>,
    /// Regex operands: `-match`, `-replace`, `Select-String`, `[regex]`, ….
    pub matches: Vec<Word>,
    pub quality: ParseQuality,
}

pub(super) fn analyze(text: &str) -> Out {
    let p = read(text);
    if p.failed {
        let (commands, redirects) = lex::commands(text, 0..text.len());
        let mut accesses: Vec<_> = commands.iter().flat_map(access::from_command).collect();
        accesses.extend(redirects.into_iter().filter_map(access::from_redirect));
        return Out {
            quality: ParseQuality {
                errors: p.errors,
                lexed: commands.len(),
                cancelled: false,
            },
            commands,
            accesses,
            matches: Vec::new(),
        };
    }
    let mut out = p.out;
    out.quality.errors = p.errors;
    if p.errors > 0 {
        // PowerShell runs nothing of a file with a syntax error, so something
        // was misread. Which part is not known.
        out.commands.iter_mut().for_each(|c| c.degraded = true);
        out.accesses.iter_mut().for_each(|a| a.degraded = true);
    }
    out.commands.sort_by_key(|c| c.span.start);
    out
}

/// Strings (here-strings too) and comments, for rules and checks that read
/// raw text. `None` if the text cannot be read.
pub(crate) struct Text {
    pub strings: Vec<Span>,
    pub comments: Vec<Span>,
}

pub(crate) fn text_parts(text: &str) -> Option<Text> {
    let p = read(text);
    (!p.failed).then_some(Text {
        strings: p.strings,
        comments: p.comments,
    })
}

fn read(text: &str) -> Reader<'_> {
    let mut p = Reader {
        t: text,
        b: text.as_bytes(),
        end: text.len(),
        ..Reader::default()
    };
    p.statements(None);
    p
}

/// The words an expression or command is known to give; `None` if it is
/// anything but plain values.
type Val = Option<Vec<Word>>;

/// One argument in command mode.
struct Arg {
    word: Word,
    /// Its values: `a, b` has two, `(Join-Path a b)` the joined path.
    vals: Vec<Word>,
    /// Starts with a quote, so it is no parameter name.
    quoted: bool,
    splat: bool,
}

#[derive(Default)]
struct Reader<'a> {
    t: &'a str,
    b: &'a [u8],
    i: usize,
    end: usize,
    out: Out,
    strings: Vec<Span>,
    comments: Vec<Span>,
    vars: HashMap<String, Val>,
    errors: usize,
    /// Give up: use the lexer.
    failed: bool,
    depth: usize,
    /// Inside `param( … )` or a function's `( … )`.
    in_params: bool,
    /// Depth of the statements in a `switch -Regex` block.
    regex_cases: Option<usize>,
    scopes: Vec<u32>,
    next_scope: u32,
    nested: bool,
}

/// How a cmdlet uses its path operands.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    Paths(AccessMode),
    /// `Copy-Item`, `Move-Item`: source, then destination.
    Transfer(AccessMode),
    /// `Rename-Item path newname`.
    Rename,
    /// `Select-String pattern path`.
    Search,
    /// Write, or append with `-Append`.
    WriteOut,
    /// `New-Item path -Name x`.
    New,
    /// First operand only, the second is something else (`Set-Content p v`).
    First(AccessMode),
}

/// Cmdlets and their default aliases that touch files.
const CMDLETS: &[(&[&str], Use)] = &[
    (
        &["get-content", "gc", "cat", "type"],
        Use::Paths(AccessMode::Read),
    ),
    (&["select-string", "sls"], Use::Search),
    (
        &["set-content", "sc", "clear-content", "clc"],
        Use::First(AccessMode::Write),
    ),
    (&["add-content", "ac"], Use::First(AccessMode::Append)),
    (&["out-file", "tee-object", "tee"], Use::WriteOut),
    (&["new-item", "ni", "mkdir", "md"], Use::New),
    (
        &["remove-item", "ri", "rm", "rd", "del", "erase", "rmdir"],
        Use::Paths(AccessMode::Delete),
    ),
    (
        &["move-item", "mi", "mv", "move"],
        Use::Transfer(AccessMode::Move),
    ),
    (
        &["copy-item", "cpi", "cp", "copy"],
        Use::Transfer(AccessMode::Read),
    ),
    (&["rename-item", "rni", "ren"], Use::Rename),
    (
        &["test-path", "get-item", "gi", "resolve-path", "rvpa"],
        Use::Paths(AccessMode::Exists),
    ),
    (
        &["get-childitem", "gci", "ls", "dir"],
        Use::First(AccessMode::List),
    ),
];

/// Parameters of the cmdlets above that take a value and are no path.
const VALUE_PARAMS: &[&str] = &[
    "encoding",
    "filter",
    "include",
    "exclude",
    "erroraction",
    "warningaction",
    "informationaction",
    "errorvariable",
    "warningvariable",
    "outvariable",
    "outbuffer",
    "pipelinevariable",
    "value",
    "totalcount",
    "head",
    "first",
    "tail",
    "last",
    "stream",
    "itemtype",
    "type",
    "delimiter",
    "readcount",
    "credential",
    "width",
    "inputobject",
    "context",
    "pathtype",
    "depth",
    "attributes",
    "property",
    "stackname",
    "culture",
    "workingdirectory",
    "verb",
    "windowstyle",
];
const SHORT_VALUE_PARAMS: &[&str] = &["ea", "wa", "ev", "ov", "wv"];
const PATH_PARAMS: &[&str] = &["path", "literalpath", "filepath", "lp", "pspath"];

/// Variable names for the git program (`& $gitExe`), without `_`.
const GIT_VARS: &[&str] = &[
    "git",
    "gitexe",
    "gitpath",
    "gitcmd",
    "gitcommand",
    "gitbin",
    "gitexecutable",
];

fn word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `w` without outer quotes: static text or source.
fn shown(w: &Word) -> &str {
    w.display()
}

/// Full name of a parameter from its unambiguous start (`-Lit`, `-Enc`).
fn is_param(given: &str, names: &[&str]) -> bool {
    names
        .iter()
        .any(|n| *n == given || (given.len() >= 3 && n.starts_with(given)))
}

/// `$env:GIT_DIR\refs` → `$GIT_DIR/refs`.
fn as_posix(raw: &str) -> String {
    let p = raw.replace('\\', "/");
    let lower = p.to_ascii_lowercase();
    for (from, to) in [("$env:git_dir", "$GIT_DIR"), ("${env:git_dir}", "$GIT_DIR")] {
        if lower.starts_with(from) {
            return format!("{to}{}", &p[from.len()..]);
        }
    }
    p
}

fn path_expr(w: &Word) -> PathExpr {
    let raw = shown(w).to_string();
    let rel = git_rel(&as_posix(&raw));
    PathExpr {
        dynamic: match &rel {
            Some(r) => r.contains('$'),
            None => w.text.is_none(),
        },
        raw,
        git_rel: rel,
    }
}

impl<'a> Reader<'a> {
    // ------------------------------------------------------------ basics

    fn at(&self, i: usize) -> u8 {
        if i < self.end { self.b[i] } else { 0 }
    }
    fn cur(&self) -> u8 {
        self.at(self.i)
    }
    fn done(&self) -> bool {
        self.i >= self.end
    }
    fn starts(&self, s: &str) -> bool {
        self.b[self.i..self.end].starts_with(s.as_bytes())
    }
    /// Past one character.
    fn bump(&mut self) {
        if self.done() {
            return;
        }
        self.i += 1;
        while self.i < self.end && !self.t.is_char_boundary(self.i) {
            self.i += 1;
        }
    }
    fn fail(&mut self) {
        self.failed = true;
        self.errors += 1;
        self.i = self.end;
    }
    fn src(&self, r: Span) -> String {
        cap(&self.t[r], 256)
    }
    fn dynamic(&self, r: Span) -> Word {
        Word {
            text: None,
            raw: self.src(r.clone()),
            span: r,
        }
    }

    /// Blanks, comments and continued lines; with `newlines`, line ends too.
    fn skip(&mut self, newlines: bool) {
        while !self.done() {
            match self.cur() {
                b' ' | b'\t' | b'\r' | 0x0b | 0x0c => self.i += 1,
                b'\n' if newlines => self.i += 1,
                b'`' if self.at(self.i + 1) == b'\n' => self.i += 2,
                b'`' if self.at(self.i + 1) == b'\r' && self.at(self.i + 2) == b'\n' => self.i += 3,
                b'#' => {
                    let start = self.i;
                    while !self.done() && !matches!(self.cur(), b'\n' | b'\r') {
                        self.i += 1;
                    }
                    self.comments.push(start..self.i);
                }
                b'<' if self.at(self.i + 1) == b'#' => {
                    let start = self.i;
                    match self.t[self.i..self.end].find("#>") {
                        Some(k) => self.i += k + 2,
                        None => {
                            self.errors += 1;
                            self.i = self.end;
                        }
                    }
                    self.comments.push(start..self.i);
                }
                _ => break,
            }
        }
    }

    // -------------------------------------------------------- statements

    /// Statements up to `close`, which is consumed.
    fn statements(&mut self, close: Option<u8>) -> Val {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.fail();
        }
        let mut vals: Val = Some(Vec::new());
        let mut closed = close.is_none();
        while !self.done() {
            self.skip(true);
            let at = self.i;
            match self.cur() {
                _ if self.done() => break,
                c if Some(c) == close => {
                    self.i += 1;
                    closed = true;
                    break;
                }
                b';' | b'|' | b'&' if self.cur() != b'&' || self.at(self.i + 1) == b'&' => {
                    self.i += 1; // `&&` and a line that starts with `|`
                    if self.cur() == b'&' {
                        self.i += 1;
                    }
                }
                b')' | b'}' | b']' => {
                    self.errors += 1;
                    self.i += 1;
                }
                _ => {
                    let v = self.pipeline();
                    match (&mut vals, v) {
                        (Some(all), Some(v)) => all.extend(v),
                        _ => vals = None,
                    }
                    if self.i == at {
                        self.bump();
                    }
                }
            }
        }
        if !closed {
            self.errors += 1;
        }
        self.depth -= 1;
        vals
    }

    /// `a | b | c`, up to the end of the statement.
    fn pipeline(&mut self) -> Val {
        self.depth += 1;
        if self.depth > 2 * MAX_DEPTH {
            self.fail();
        }
        let mut v = self.element();
        loop {
            self.skip(false);
            if self.cur() != b'|' {
                break;
            }
            self.i += 1 + usize::from(self.at(self.i + 1) == b'|');
            self.skip(true);
            self.element();
            v = None;
        }
        if self.cur() == b'&' && !self.done() {
            // `a && b`, or `a &` (runs in the background)
            self.i += 1 + usize::from(self.at(self.i + 1) == b'&');
            v = None;
        }
        self.depth -= 1;
        v
    }

    fn element(&mut self) -> Val {
        self.skip(false);
        let c = self.cur();
        let next = self.at(self.i + 1);
        match c {
            _ if self.done() => None,
            b'&' | b'.' if matches!(next, b' ' | b'\t' | b'"' | b'\'' | b'$' | b'(' | b'{') => {
                self.command(true)
            }
            b'&' if next.is_ascii_alphabetic() => self.command(true),
            b'0'..=b'9' => {
                let rest = &self.b[self.i..self.end];
                let n = rest
                    .iter()
                    .position(|c| !(c.is_ascii_alphanumeric() || *c == b'.'))
                    .unwrap_or(rest.len());
                let tok = self.t[self.i..self.i + n].to_ascii_lowercase();
                let num = tok.trim_end_matches(|c: char| "bdklmgtpu".contains(c));
                if num.parse::<f64>().is_ok() || tok.starts_with("0x") || tok.contains("..") {
                    self.expr(false)
                } else {
                    self.command(false) // `7z x a.zip`
                }
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'/' | b'~' | b'\\' | b'.' | b'?' | b'%' | b'*' => {
                let n = self.b[self.i..self.end]
                    .iter()
                    .position(|&c| !(word_byte(c) || c == b'-'))
                    .unwrap_or(self.end - self.i);
                let name = self.t[self.i..self.i + n].to_ascii_lowercase();
                let after = self.at(self.i + n);
                if matches!(
                    after,
                    0 | b' ' | b'\t' | b'\r' | b'\n' | b'(' | b'{' | b';' | b'}' | b')'
                ) && self.keyword(&name, n)
                {
                    self.more_blocks(&name);
                    return None;
                }
                self.command(false)
            }
            _ if c >= 0x80 => self.command(false),
            _ => self.expr(false),
        }
    }

    /// Statement keywords; `false` if `name` is none. `n`: its length.
    fn keyword(&mut self, name: &str, n: usize) -> bool {
        match name {
            "return" | "throw" | "exit" | "break" | "continue" => {
                self.i += n;
                self.skip(false);
                if !matches!(self.cur(), 0 | b'\n' | b';' | b'}' | b')' | b'|') {
                    self.pipeline();
                }
            }
            "using" => {
                while !self.done() && !matches!(self.cur(), b'\n' | b';') {
                    self.i += 1;
                }
            }
            "param" => {
                self.i += n;
                self.skip(true);
                self.params();
            }
            "function" | "filter" | "workflow" | "configuration" => {
                self.i += n;
                self.skip(true);
                while !self.done()
                    && !self.cur().is_ascii_whitespace()
                    && !matches!(self.cur(), b'(' | b'{')
                {
                    self.i += 1;
                }
                self.skip(true);
                self.params();
                self.block();
            }
            "class" | "enum" => {
                while !self.done() && !matches!(self.cur(), b'{' | b';') {
                    self.i += 1;
                }
                self.block();
            }
            "if" | "elseif" | "else" | "while" | "until" | "do" | "for" | "foreach" | "try"
            | "catch" | "finally" | "trap" | "begin" | "process" | "end" | "clean"
            | "dynamicparam" | "switch" | "parallel" | "sequence" | "inlinescript" | "data" => {
                let back = self.i;
                self.i += n;
                self.skip(true);
                let mut regex = false;
                while name == "switch" && self.cur() == b'-' {
                    let a = self.i;
                    while !self.done() && !self.cur().is_ascii_whitespace() {
                        self.i += 1;
                    }
                    regex |= self.t[a..self.i].to_ascii_lowercase().starts_with("-r");
                    self.skip(true);
                }
                while matches!(name, "catch" | "trap") && matches!(self.cur(), b'[' | b',') {
                    if self.cur() == b',' || self.type_literal().is_none() {
                        self.bump();
                    }
                    self.skip(true);
                }
                match self.cur() {
                    b'(' if !self.done() => {
                        self.i += 1;
                        self.statements(Some(b')'));
                    }
                    b'{' => {}
                    // a program or function that has this name
                    _ if matches!(name, "process" | "end" | "clean" | "data" | "sequence") => {
                        self.i = back;
                        return false;
                    }
                    _ => {}
                }
                let old = self.regex_cases;
                self.regex_cases = regex.then_some(self.depth + 1);
                self.block();
                self.regex_cases = old;
            }
            _ => return false,
        }
        true
    }

    /// `else`, `catch`, … after a block, also where the statement is a value:
    /// `$x = if (a) { b } else { c }`.
    fn more_blocks(&mut self, first: &str) {
        let mut name = first.to_string();
        while matches!(name.as_str(), "if" | "elseif" | "try" | "catch") {
            let (back, comments) = (self.i, self.comments.len());
            self.skip(true);
            let n = self.b[self.i..self.end]
                .iter()
                .position(|&c| !(word_byte(c) || c == b'-'))
                .unwrap_or(self.end - self.i);
            name = self.t[self.i..self.i + n].to_ascii_lowercase();
            if !matches!(name.as_str(), "else" | "elseif" | "catch" | "finally") {
                self.i = back;
                self.comments.truncate(comments);
                return;
            }
            self.keyword(&name, n);
        }
    }

    /// `( … )` of `param` or a function: defaults are not values.
    fn params(&mut self) {
        if self.cur() == b'(' && !self.done() {
            self.i += 1;
            let old = std::mem::replace(&mut self.in_params, true);
            self.statements(Some(b')'));
            self.in_params = old;
        }
    }

    /// `{ … }` after a keyword, maybe on the next line.
    fn block(&mut self) {
        let (back, comments) = (self.i, self.comments.len());
        self.skip(true);
        if self.cur() == b'{' && !self.done() {
            self.i += 1;
            let old = std::mem::take(&mut self.in_params);
            self.statements(Some(b'}'));
            self.in_params = old;
        } else {
            self.i = back;
            self.comments.truncate(comments);
        }
    }

    // ----------------------------------------------------------- strings

    /// `'…'` at the cursor.
    fn single(&mut self) -> Word {
        let start = self.i;
        self.i += 1;
        let mut text = String::new();
        loop {
            let from = self.i;
            while !self.done() && self.cur() != b'\'' {
                self.i += 1;
            }
            text.push_str(&self.t[from..self.i]);
            if self.done() {
                self.fail();
                break;
            }
            self.i += 1;
            if self.cur() != b'\'' {
                break;
            }
            text.push('\'');
            self.i += 1;
        }
        self.string(start, Some(text))
    }

    fn string(&mut self, start: usize, text: Option<String>) -> Word {
        self.strings.push(start..self.i);
        Word {
            text,
            raw: self.src(start..self.i),
            span: start..self.i,
        }
    }

    /// `"…"` at the cursor. Commands in `$( … )` are read.
    fn double(&mut self) -> Word {
        let start = self.i;
        self.i += 1;
        let mut text = Some(String::new());
        loop {
            if self.done() {
                self.fail();
                break;
            }
            if self.cur() == b'"' {
                self.i += 1;
                if self.cur() != b'"' || self.done() {
                    break;
                }
            }
            self.expandable(&mut text);
        }
        self.string(start, text)
    }

    /// One character or expansion of an expandable string.
    fn expandable(&mut self, text: &mut Option<String>) {
        match self.cur() {
            b'`' => {
                self.i += 1;
                let from = self.i;
                self.bump();
                if let Some(t) = text {
                    match &self.t[from..self.i] {
                        "n" => t.push('\n'),
                        "r" => t.push('\r'),
                        "t" => t.push('\t'),
                        "0" => t.push('\0'),
                        "\n" | "\r" => {}
                        c => t.push_str(c),
                    }
                }
            }
            b'$' => {
                if self.expansion() {
                    *text = None;
                } else {
                    self.i += 1;
                    if let Some(t) = text {
                        t.push('$');
                    }
                }
            }
            _ => {
                let from = self.i;
                self.bump();
                if let Some(t) = text {
                    t.push_str(&self.t[from..self.i]);
                }
            }
        }
    }

    /// `$name`, `$scope:name`, `${…}`, `$( … )`, `$_`, `$?`: past it. `false`
    /// (nothing read) if the `$` is only a character.
    fn expansion(&mut self) -> bool {
        match self.at(self.i + 1) {
            b'(' => {
                self.i += 2;
                self.statements(Some(b')'));
            }
            b'{' => {
                self.i += 2;
                while !self.done() && !matches!(self.cur(), b'}' | b'\n') {
                    self.i += 1;
                }
                if self.cur() == b'}' {
                    self.i += 1;
                }
            }
            b'?' | b'^' | b'$' => self.i += 2,
            c if word_byte(c) || c >= 0x80 => {
                self.i += 1;
                loop {
                    let c = self.cur();
                    if word_byte(c) || c >= 0x80 {
                        self.i += 1;
                    } else if c == b':' && word_byte(self.at(self.i + 1)) {
                        self.i += 2;
                    } else {
                        break;
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// `@'`, `@"` and a line end: a here-string, up to `'@` at a line start.
    fn here_string(&mut self) -> Option<Word> {
        let quote = self.at(self.i + 1);
        if self.cur() != b'@' || !matches!(quote, b'\'' | b'"') {
            return None;
        }
        let nl = self.b[self.i + 2..self.end]
            .iter()
            .position(|c| !matches!(c, b' ' | b'\t' | b'\r'))?;
        let body = self.i + 2 + nl;
        if self.at(body) != b'\n' {
            return None;
        }
        let start = self.i;
        let close = [b'\n', quote, b'@'];
        let mut text = Some(String::new());
        self.i = body;
        loop {
            if self.done() {
                self.fail();
                break;
            }
            if self.b[self.i..self.end].starts_with(&close) {
                self.i += 3;
                break;
            }
            if quote == b'"' && self.cur() != b'\n' {
                self.expandable(&mut text);
                continue;
            }
            // to the next line end, which may start the closing mark
            let from = self.i;
            self.i += 1;
            while !self.done() && self.cur() != b'\n' && quote == b'\'' {
                self.i += 1;
            }
            if let Some(t) = &mut text {
                t.push_str(&self.t[from..self.i]);
            }
        }
        let text = text.map(|t| t.trim_start_matches('\n').to_string());
        Some(self.string(start, text))
    }

    // ------------------------------------------------------ command mode

    /// Ends a word in command mode.
    fn ends_word(c: u8) -> bool {
        matches!(
            c,
            b' ' | b'\t'
                | b'\r'
                | b'\n'
                | b';'
                | b'|'
                | b'&'
                | b'('
                | b')'
                | b'{'
                | b'}'
                | b','
                | b'<'
                | b'>'
        )
    }

    /// A word without quotes around it, which may hold quoted parts.
    fn bareword(&mut self) -> Word {
        let start = self.i;
        let mut text = Some(String::new());
        while !self.done() && !Self::ends_word(self.cur()) {
            match self.cur() {
                b'`' if matches!(self.at(self.i + 1), b'\n' | b'\r') => break,
                b'\'' => {
                    let w = self.single();
                    if let (Some(t), Some(s)) = (&mut text, w.text) {
                        t.push_str(&s);
                    }
                }
                b'"' => {
                    let w = self.double();
                    match (&mut text, w.text) {
                        (Some(t), Some(s)) => t.push_str(&s),
                        _ => text = None,
                    }
                }
                _ => self.expandable(&mut text),
            }
        }
        Word {
            text,
            raw: self.src(start..self.i),
            span: start..self.i,
        }
    }

    /// `.name`, `[…]`, `(…)` right after a value; whether there was any.
    fn members(&mut self) -> bool {
        let mut any = false;
        loop {
            match self.cur() {
                _ if self.done() => return any,
                b'.' if word_byte(self.at(self.i + 1))
                    || matches!(self.at(self.i + 1), b'\'' | b'"' | b'$') =>
                {
                    self.i += 1;
                    self.member_name();
                }
                b':' if self.at(self.i + 1) == b':' => {
                    self.i += 2;
                    self.member_name();
                }
                b'[' => {
                    self.i += 1;
                    self.statements(Some(b']'));
                }
                b'(' if any => {
                    self.i += 1;
                    self.call_args();
                }
                _ => return any,
            }
            any = true;
        }
    }

    /// One argument, with the parts of `a, b`.
    fn arg(&mut self) -> Arg {
        let start = self.i;
        let first = self.cur();
        let mut splat = false;
        let mut words: Vec<Word> = Vec::new();
        let mut vals: Vec<Word> = Vec::new();
        loop {
            let at = self.i;
            let (mut w, mut v) = (None, None);
            match self.cur() {
                b'\'' => w = Some(self.single()),
                b'"' => w = Some(self.double()),
                b'@' => match self.here_string() {
                    Some(s) => w = Some(s),
                    None if self.at(self.i + 1) == b'(' => {
                        self.i += 2;
                        v = self.statements(Some(b')'));
                    }
                    None if self.at(self.i + 1) == b'{' => {
                        self.i += 2;
                        self.hash();
                    }
                    None => {
                        self.i += 1;
                        splat = true;
                        while word_byte(self.cur()) {
                            self.i += 1;
                        }
                    }
                },
                b'(' => {
                    self.i += 1;
                    v = self.statements(Some(b')'));
                }
                b'{' => {
                    self.i += 1;
                    self.statements(Some(b'}'));
                }
                b'$' if self.at(self.i + 1) != b'(' && self.expansion() => {
                    if !self.members() && !self.done() && !Self::ends_word(self.cur()) {
                        self.bareword();
                    }
                }
                _ => w = Some(self.bareword()),
            }
            if self.i == at {
                self.bump();
            }
            if matches!(self.b[at], b'\'' | b'"' | b'(' | b'@') {
                let from = self.i;
                if self.members() {
                    let kept = self.keeps_value(from);
                    w = None;
                    v = v.filter(|_| kept);
                }
            }
            let word = w.unwrap_or_else(|| self.dynamic(at..self.i));
            vals.extend(v.filter(|v| !v.is_empty()).unwrap_or(vec![word.clone()]));
            words.push(word);
            let (back, comments) = (self.i, self.comments.len());
            self.skip(false);
            if self.cur() != b',' || self.done() {
                self.i = back;
                self.comments.truncate(comments);
                break;
            }
            self.i += 1;
            self.skip(true);
            if self.done() {
                break;
            }
        }
        let word = match <[Word; 1]>::try_from(words) {
            Ok([w]) => w,
            Err(words) => {
                let text: Option<Vec<&str>> = words.iter().map(|w| w.text.as_deref()).collect();
                Word {
                    text: text.map(|t| t.join(",")),
                    raw: self.src(start..self.i),
                    span: start..self.i,
                }
            }
        };
        Arg {
            word,
            vals,
            quoted: matches!(first, b'\'' | b'"'),
            splat,
        }
    }

    /// Members that give the same path or program: `(…).Trim()`, `.Source`.
    fn keeps_value(&self, from: usize) -> bool {
        matches!(
            self.t[from..self.i].to_ascii_lowercase().as_str(),
            ".trim()"
                | ".trimend()"
                | ".tostring()"
                | ".fullname"
                | ".path"
                | ".providerpath"
                | ".source"
                | ".definition"
        )
    }

    fn command(&mut self, called: bool) -> Val {
        let start = self.i;
        if called {
            self.i += 1; // `&` or `.`
            self.skip(false);
        }
        if self.done() {
            return None;
        }
        let first = self.cur();
        let name = if !called && !matches!(first, b'\'' | b'"' | b'(' | b'{' | b'$' | b'@') {
            let w = self.bareword();
            if self.i == start {
                self.bump();
            }
            Arg {
                vals: vec![w.clone()],
                word: w,
                quoted: false,
                splat: false,
            }
        } else {
            self.arg()
        };
        let mut args: Vec<Arg> = Vec::new();
        let mut end = self.i;
        loop {
            self.skip(false);
            match self.cur() {
                _ if self.done() => break,
                b'\n' | b';' | b'|' | b'&' | b')' | b'}' => break,
                b'>' => self.redirect(),
                b'0'..=b'9' | b'*' if self.at(self.i + 1) == b'>' => {
                    self.i += 1;
                    self.redirect();
                }
                b'<' | b',' => self.i += 1,
                _ if self.starts("--% ") => {
                    self.i += 4;
                    self.verbatim(&mut args);
                    end = self.i;
                }
                _ => {
                    args.push(self.arg());
                    end = self.i;
                }
            }
        }
        self.finish(name, args, start..end)
    }

    /// The rest of the line after `--%`: words for a program, as they are.
    fn verbatim(&mut self, args: &mut Vec<Arg>) {
        while !self.done() && !matches!(self.cur(), b'\n' | b'|') {
            let from = self.i;
            if self.cur().is_ascii_whitespace() {
                self.i += 1;
                continue;
            }
            while !self.done() && !self.cur().is_ascii_whitespace() && self.cur() != b'|' {
                self.i += 1;
            }
            let w = Word {
                text: Some(self.t[from..self.i].replace('"', "")),
                raw: self.src(from..self.i),
                span: from..self.i,
            };
            args.push(Arg {
                vals: vec![w.clone()],
                word: w,
                quoted: false,
                splat: false,
            });
        }
    }

    /// `> file`, `>> file`, `2>&1`; the cursor is on the first `>`.
    fn redirect(&mut self) {
        self.i += 1;
        let append = self.cur() == b'>';
        self.i += usize::from(append);
        if self.cur() == b'&' {
            self.i += 1;
            while self.cur().is_ascii_digit() {
                self.i += 1;
            }
            return;
        }
        self.skip(false);
        if self.done() || matches!(self.cur(), b'\n' | b';' | b')' | b'}' | b'|') {
            return;
        }
        let a = self.arg();
        let mode = if append {
            AccessMode::Append
        } else {
            AccessMode::Write
        };
        self.path(&a, mode, AccessVia::Redirect);
    }

    // ------------------------------------------------------- expressions

    /// An expression, up to the end of the statement; with `one`, also up to
    /// a comma.
    fn expr(&mut self, one: bool) -> Val {
        let patterns = self.out.matches.len();
        let mut blocks = false;
        // values so far; `None`: more than plain values
        let mut vals: Val = Some(Vec::new());
        // the only thing so far is this variable (an assignment's target)
        let mut target: Option<String> = None;
        let mut tokens = 0;
        let mut ty: Option<String> = None;
        let mut value = false; // the last token was a value
        let mut more = true; // an operand must follow, maybe on the next line
        let mut pattern = false; // the next operand is a regex
        let first = self.i;
        while !self.done() {
            let glued = self.i;
            self.skip(more && self.i != first);
            let glued = value && self.i == glued;
            let at = self.i;
            if self.done() {
                break;
            }
            let c = self.cur();
            let operand: Option<Val>;
            match c {
                b'\n' | b';' | b'|' | b'&' | b')' | b'}' | b']' => break,
                b',' if one => break,
                b',' => {
                    self.i += 1;
                    (value, more) = (false, true);
                    continue;
                }
                b'\'' => operand = Some(Some(vec![self.single()])),
                b'"' => operand = Some(Some(vec![self.double()])),
                b'@' => {
                    operand = Some(match self.here_string() {
                        Some(w) => Some(vec![w]),
                        None if self.at(at + 1) == b'(' => {
                            self.i += 2;
                            self.statements(Some(b')'))
                        }
                        None if self.at(at + 1) == b'{' => {
                            self.i += 2;
                            self.hash();
                            None
                        }
                        None => {
                            self.i += 1;
                            None
                        }
                    });
                }
                b'(' => {
                    self.i += 1;
                    if glued {
                        self.call_args();
                        vals = None;
                        continue;
                    }
                    operand = Some(self.statements(Some(b')')));
                }
                b'{' => {
                    self.i += 1;
                    blocks = true;
                    self.statements(Some(b'}'));
                    vals = None;
                    (value, more) = (true, false);
                    continue;
                }
                b'[' if glued => {
                    // `.Method[int]()`
                    if !self.at(at + 1).is_ascii_alphabetic() || self.type_literal().is_none() {
                        self.i += 1;
                        self.statements(Some(b']'));
                    }
                    (vals, target) = (None, None);
                    continue;
                }
                b'[' => {
                    ty = self.type_literal();
                    if ty.is_none() {
                        self.bump();
                    }
                    (value, more) = (false, false);
                    continue;
                }
                b'$' if self.expansion() => {
                    let w = self.dynamic(at..self.i);
                    if self.b[at + 1] == b'(' {
                        operand = Some(None);
                    } else {
                        if tokens == 0 {
                            target = Some(var_name(&w.raw));
                        }
                        operand = Some(Some(vec![w]));
                    }
                }
                b':' if self.at(at + 1) == b':' => {
                    self.i += 2;
                    let name = self.member_name();
                    if self.cur() == b'(' {
                        self.i += 1;
                        let args = self.call_args();
                        let t = ty.take().unwrap_or_default();
                        let r = self.static_call(&t, &name, &args, at..self.i);
                        operand = Some(r);
                    } else {
                        vals = None;
                        value = true;
                        continue;
                    }
                }
                // `${x}?.y`, `${x}?[0]`
                b'?' if glued && matches!(self.at(at + 1), b'.' | b'[') => {
                    self.i += 1;
                    vals = None;
                    continue;
                }
                b'.' if glued && self.at(at + 1) != b'.' => {
                    self.i += 1;
                    self.member_name();
                    if self.cur() == b'(' {
                        self.i += 1;
                        self.call_args();
                    }
                    target = None;
                    if !self.keeps_value(at) {
                        vals = None;
                    }
                    continue;
                }
                b'-' if self.at(at + 1).is_ascii_alphabetic() => {
                    self.i += 1;
                    let op = self.member_name();
                    let op = op.strip_prefix(['c', 'i']).unwrap_or(&op);
                    pattern = matches!(op, "match" | "notmatch" | "replace" | "split");
                    (vals, target) = (None, None);
                    (value, more) = (false, true);
                    continue;
                }
                b'>' => {
                    self.redirect();
                    vals = None;
                    continue;
                }
                b'0'..=b'9' if self.at(at + 1) == b'>' => {
                    self.i += 1;
                    continue;
                }
                b'=' => {
                    self.i += 1;
                    self.skip(true);
                    let before = if at > first { self.b[at - 1] } else { 0 };
                    let plain = !matches!(before, b'+' | b'-' | b'*' | b'/' | b'%' | b'?');
                    let v = self.pipeline().filter(|_| plain);
                    if let Some(name) = target {
                        self.assign(&name, v, first..self.i);
                    }
                    return None;
                }
                _ if word_byte(c) || c >= 0x80 => {
                    while !self.done() && (word_byte(self.cur()) || self.cur() >= 0x80) {
                        self.i += 1;
                    }
                    if self.t[at..self.i].eq_ignore_ascii_case("in") && tokens == 1 {
                        // `foreach ($x in …)`
                        if let Some(name) = target {
                            self.vars.insert(name, None);
                        }
                        self.pipeline();
                        return None;
                    }
                    vals = None;
                    (value, more) = (true, false);
                    tokens += 1;
                    continue;
                }
                _ => {
                    self.bump();
                    // `$x++` ends here, `$x +` does not
                    let post = matches!(c, b'+' | b'-') && self.cur() == c && value;
                    if post {
                        self.i += 1;
                    }
                    vals = None;
                    (value, more) = (post, !post);
                    continue;
                }
            }
            // an operand
            let v = operand.flatten();
            let cast = ty.take();
            tokens += 1;
            if tokens > 1 {
                target = None;
            }
            if pattern || cast.is_some_and(|t| is_regex(&t)) {
                self.patterns(v.as_deref().unwrap_or_default());
                pattern = false;
            } else if tokens == 1
                && self.regex_cases == Some(self.depth.saturating_sub(1))
                && matches!(c, b'\'' | b'"')
            {
                self.patterns(v.as_deref().unwrap_or_default());
            }
            match (&mut vals, v) {
                (Some(all), Some(v)) => all.extend(v),
                _ => vals = None,
            }
            (value, more) = (true, false);
        }
        // `$x -match a -or $x -match b` is one test: read it as one pattern
        if !blocks && self.out.matches.len() > patterns + 1 {
            let all = self.out.matches.split_off(patterns);
            let inside = |w: &Word| first <= w.span.start && w.span.end <= self.i;
            if all.iter().all(inside) {
                let from = all.iter().map(|w| w.span.start).min().unwrap_or(first);
                let to = all.iter().map(|w| w.span.end).max().unwrap_or(self.i);
                let w = self.dynamic(from..to);
                self.out.matches.push(w);
            } else {
                self.out.matches.extend(all);
            }
        }
        vals
    }

    /// A member's name; empty for `.'a b'` and `.$name`, which are read.
    fn member_name(&mut self) -> String {
        match self.cur() {
            b'\'' => drop(self.single()),
            b'"' => drop(self.double()),
            b'$' if self.expansion() => {}
            _ => {}
        }
        let from = self.i;
        while word_byte(self.cur()) {
            self.i += 1;
        }
        self.t[from..self.i].to_ascii_lowercase()
    }

    /// Arguments of a method, up to the `)`, which is consumed.
    fn call_args(&mut self) -> Vec<Val> {
        self.depth += 1;
        if self.depth > 2 * MAX_DEPTH {
            self.fail();
        }
        let mut out = Vec::new();
        loop {
            self.skip(true);
            let at = self.i;
            match self.cur() {
                _ if self.done() => {
                    self.errors += 1;
                    break;
                }
                b')' => {
                    self.i += 1;
                    break;
                }
                b',' => self.i += 1,
                _ => {
                    let v = self.expr(true);
                    out.push(v);
                    if self.i == at {
                        self.bump();
                    }
                }
            }
        }
        self.depth -= 1;
        out
    }

    /// `[Type]`, `[Attribute(…)]` at the cursor: its lower-case name without
    /// `System.`. `None` (nothing read) if it is something else.
    fn type_literal(&mut self) -> Option<String> {
        let start = self.i;
        let mut depth = 0usize;
        while !self.done() && self.i - start < MAX_TYPE {
            match self.cur() {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        self.i += 1;
                        let name = self.t[start + 1..self.i - 1].trim().to_ascii_lowercase();
                        return Some(name.trim_start_matches("system.").to_string());
                    }
                }
                b'(' if depth == 1 => {
                    let name = self.t[start + 1..self.i].trim().to_ascii_lowercase();
                    self.i += 1;
                    let args = self.call_args();
                    if name.ends_with("validatepattern") {
                        self.patterns(args.first().and_then(Option::as_deref).unwrap_or_default());
                    }
                    self.skip(true);
                    if self.cur() == b']' {
                        self.i += 1;
                    }
                    return Some(name);
                }
                c if word_byte(c)
                    || c.is_ascii_whitespace()
                    || matches!(c, b'.' | b',' | b'+' | b'`' | b'*' | b'&') => {}
                _ => break,
            }
            self.i += 1;
        }
        self.i = start;
        None
    }

    /// `key = value` pairs up to the `}`, which is consumed.
    fn hash(&mut self) {
        while !self.done() {
            self.skip(true);
            let at = self.i;
            match self.cur() {
                b'}' => {
                    self.i += 1;
                    return;
                }
                b';' => self.i += 1,
                b'=' => {
                    self.i += 1;
                    self.skip(true);
                    self.pipeline();
                }
                b'\'' => drop(self.single()),
                b'"' => drop(self.double()),
                b'(' => {
                    self.i += 1;
                    self.statements(Some(b')'));
                }
                b'$' if self.expansion() => {}
                _ => self.bump(),
            }
            if self.failed {
                return;
            }
            debug_assert!(self.i > at || self.done());
        }
        self.errors += 1;
    }

    // ------------------------------------------------------------- facts

    fn assign(&mut self, name: &str, v: Val, span: Span) {
        if let Some(key) = name.strip_prefix("env:") {
            // names keep their case: `$env:GIT_DIR`
            let from = span.start + self.t[span.clone()].find(':').map_or(0, |k| k + 1);
            let key = self.t.get(from..from + key.len()).unwrap_or(key);
            let value = match v.as_deref() {
                Some([w]) => w.clone(),
                _ => self.dynamic(span.clone()),
            };
            self.export(key.to_string(), value, span);
            return;
        }
        let v = v.filter(|v| !self.in_params && !v.is_empty());
        let v = v.map(|v| v.iter().map(|w| self.resolve(w).0).collect::<Vec<_>>());
        let same = |a: &Val, b: &Val| match (a, b) {
            (Some(a), Some(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| shown(a) == shown(b))
            }
            _ => false,
        };
        match self.vars.get_mut(name) {
            Some(old) if !same(old, &v) => *old = None,
            Some(_) => {}
            None => {
                self.vars.insert(name.to_string(), v);
            }
        }
    }

    fn export(&mut self, key: String, value: Word, span: Span) {
        self.out.commands.push(CommandCall {
            env: vec![(key, value)],
            argv: vec![Word {
                text: Some("export".into()),
                raw: "export".into(),
                span: span.start..span.start,
            }],
            span,
            degraded: false,
            nested: self.nested,
            scopes: self.scopes.clone(),
            declaration: true,
        });
    }

    /// `w` with a variable at its start replaced by the variable's value, and
    /// whether one was.
    fn resolve(&self, w: &Word) -> (Word, bool) {
        let raw = shown(w);
        if w.text.is_some() || !raw.starts_with('$') || raw.starts_with("$(") {
            return (w.clone(), false);
        }
        let end = match raw.strip_prefix("${") {
            Some(r) => r.find('}').map_or(raw.len(), |k| k + 3),
            None => raw[1..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | ':')))
                .map_or(raw.len(), |k| k + 1),
        };
        let (name, rest) = raw.split_at(end);
        let known = match self.vars.get(&var_name(name)) {
            Some(Some(v)) if rest.is_empty() || rest.starts_with(['/', '\\']) => v.as_slice(),
            _ => return (w.clone(), false),
        };
        let [v] = known else {
            return (w.clone(), false);
        };
        let full = format!("{}{rest}", shown(v));
        let fixed = v.text.is_some() && !rest.contains(['$', '`']);
        (
            Word {
                text: fixed.then(|| full.clone()),
                raw: cap(&full, 256),
                span: w.span.clone(),
            },
            true,
        )
    }

    fn patterns(&mut self, vals: &[Word]) {
        for w in vals {
            let known = match (&w.text, self.vars.get(&var_name(&w.raw))) {
                (Some(_), _) => std::slice::from_ref(w),
                (None, Some(Some(v))) => v.as_slice(),
                _ => std::slice::from_ref(w),
            };
            let strings = known.iter().filter(|w| w.raw.starts_with(['\'', '"', '@']));
            self.out.matches.extend(strings.cloned());
        }
    }

    /// Record how `a` is used as a path.
    fn path(&mut self, a: &Arg, mode: AccessMode, via: AccessVia) {
        for v in &a.vals {
            let (w, by_name) = self.resolve(v);
            if w.raw.eq_ignore_ascii_case("$null") {
                continue;
            }
            let span = if a.vals.len() > 1 && a.word.span.contains(&v.span.start) {
                v.span.clone()
            } else {
                a.word.span.clone()
            };
            self.out.accesses.push(FileAccess {
                span,
                path: path_expr(&w),
                mode,
                via,
                degraded: by_name,
            });
        }
    }

    /// `[Type]::Name(args)`.
    fn static_call(&mut self, ty: &str, name: &str, args: &[Val], span: Span) -> Val {
        let words = |i: usize| args.get(i).cloned().flatten();
        let one = |i: usize| words(i).filter(|v| v.len() == 1).map(|mut v| v.remove(0));
        if is_regex(ty) {
            let at = usize::from(!matches!(name, "new" | "escape" | "unescape"));
            self.patterns(&words(at).unwrap_or_default());
            return None;
        }
        use AccessMode::*;
        let modes: &[AccessMode] = match (ty, name) {
            ("environment", "setenvironmentvariable") => {
                if let Some(key) = one(0).and_then(|w| w.text) {
                    let value = one(1).unwrap_or_else(|| self.dynamic(span.clone()));
                    self.export(key, value, span);
                }
                return None;
            }
            ("io.path" | "path", "combine" | "join") => {
                let parts: Vec<Word> = (0..args.len()).map(one).collect::<Option<_>>()?;
                return self.joined(&parts, span).map(|w| vec![w]);
            }
            ("io.path" | "path", "getfullpath") => return words(0),
            ("io.file" | "file" | "io.directory" | "directory", _) => match name {
                "exists" => &[Exists],
                "delete" => &[Delete],
                "move" | "replace" => &[Move, Write],
                "copy" => &[Read, Write],
                "create" | "createtext" | "openwrite" | "createdirectory" => &[Write],
                n if n.starts_with("getf") || n.starts_with("enumerate") => &[List],
                n if n.starts_with("read") || n == "openread" || n == "opentext" => &[Read],
                n if n.starts_with("write") => &[Write],
                n if n.starts_with("append") => &[Append],
                _ => return None,
            },
            ("io.streamreader", "new") => &[Read],
            ("io.streamwriter", "new") => &[Write],
            _ => return None,
        };
        for (i, mode) in modes.iter().enumerate() {
            if let Some(w) = one(i) {
                let a = Arg {
                    vals: vec![w.clone()],
                    word: w,
                    quoted: true,
                    splat: false,
                };
                self.path(&a, *mode, AccessVia::Api);
            }
        }
        None
    }

    fn joined(&self, parts: &[Word], span: Span) -> Option<Word> {
        if parts.is_empty() {
            return None;
        }
        let parts: Vec<Word> = parts.iter().map(|w| self.resolve(w).0).collect();
        let full = parts
            .iter()
            .map(|w| shown(w).trim_end_matches(['/', '\\']))
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        Some(Word {
            text: parts.iter().all(|w| w.text.is_some()).then(|| full.clone()),
            raw: cap(&full, 256),
            span,
        })
    }

    /// A finished command: its facts and, for a few, its value.
    fn finish(&mut self, mut name: Arg, args: Vec<Arg>, span: Span) -> Val {
        if name.word.text.is_none() {
            self.program(&mut name);
        }
        let Some(text) = name.word.text.clone() else {
            self.push(&name, &args, None, span);
            return None;
        };
        let lower = text.to_ascii_lowercase();
        // `Microsoft.PowerShell.Management\Get-Content`
        let base = lower.rsplit(['\\', '/']).next().unwrap_or(&lower);
        let base = base.trim_end_matches(".exe");
        if matches!(base, "set-item" | "si" | "new-item" | "ni" | "set-content") {
            // `Set-Item Env:X v`
            let p = Named::read(&args);
            let all = p.paths(2).unwrap_or_default();
            let key = all.first().and_then(|w| w.text.as_deref()).unwrap_or("");
            if key.get(..4).is_some_and(|k| k.eq_ignore_ascii_case("env:")) {
                let value = p.named("value").or_else(|| all.get(1).cloned());
                let value = value.unwrap_or_else(|| self.dynamic(span.clone()));
                let key = key[4..].trim_start_matches(['/', '\\']);
                self.export(key.to_string(), value, span);
                return None;
            }
        }
        if let Some((_, usage)) = CMDLETS.iter().find(|(n, _)| n.contains(&base)) {
            self.cmdlet(*usage, base, &args);
            let program = matches!(usage, Use::Paths(AccessMode::Delete)).then_some("rm");
            self.push(&name, &args, program.or(Some(base)), span.clone());
            // `Get-Item x`, `Resolve-Path x` stand for `x`
            let same = matches!(usage, Use::Paths(AccessMode::Exists)) && base != "test-path";
            return Named::read(&args).paths(1).filter(|_| same);
        }
        match base {
            "set-location" | "sl" | "cd" | "chdir" | "push-location" | "pushd" => {
                let to = Named::read(&args).paths(1).and_then(|v| v.first().cloned());
                let cd = if base.starts_with("push") {
                    "pushd"
                } else {
                    "cd"
                };
                let to = to.map(|w| Arg {
                    vals: Vec::new(),
                    word: w,
                    quoted: true,
                    splat: false,
                });
                self.push(&name, to.as_slice(), Some(cd), span);
                return None;
            }
            "pop-location" | "popd" => self.push(&name, &[], Some("popd"), span),
            "join-path" => {
                let p = Named::read(&args);
                let mut parts = p.paths(usize::MAX).unwrap_or_default();
                for more in ["childpath", "additionalchildpath"] {
                    parts.extend(p.all(more));
                }
                self.push(&name, &args, Some(base), span.clone());
                return self.joined(&parts, span).map(|w| vec![w]);
            }
            "get-command" | "gcm" => {
                self.push(&name, &args, Some(base), span);
                let p = Named::read(&args);
                return p.named("name").or(p.pos.first().cloned()).map(|w| vec![w]);
            }
            "where-object" | "where" | "?" => {
                self.push(&name, &args, Some(base), span);
                let p = Named::read(&args);
                for op in ["match", "cmatch", "notmatch", "cnotmatch"] {
                    self.patterns(&p.all(op));
                }
            }
            "new-object" => {
                self.push(&name, &args, Some(base), span);
                let p = Named::read(&args);
                let ty = p.pos.first().or(p.all_ref("typename").first()).cloned();
                let ty = ty.and_then(|w| w.text).unwrap_or_default();
                let ty = ty.to_ascii_lowercase();
                if is_regex(ty.trim_start_matches("system.")) {
                    let list = p.all("argumentlist");
                    self.patterns(p.pos.get(1..).unwrap_or_default());
                    self.patterns(&list);
                }
            }
            "start-process" | "saps" | "start" => self.start_process(&args, span),
            "invoke-expression" | "iex" => {
                self.push(&name, &args, Some(base), span);
                if let Some(a) = args.first() {
                    self.script(a, Script::Same);
                }
            }
            "cmd" | "pwsh" | "powershell" => {
                let flag = |a: &Arg| {
                    let t = a.word.text.as_deref().unwrap_or("").to_ascii_lowercase();
                    match base {
                        "cmd" => t == "/c" || t == "/k",
                        _ => t.len() >= 2 && "-command".starts_with(&t),
                    }
                };
                let Some(k) = args.iter().position(flag) else {
                    self.push(&name, &args, Some(base), span);
                    return None;
                };
                let mut rest = args;
                rest.drain(..=k);
                let kind = if base == "cmd" {
                    Script::Cmd
                } else {
                    Script::Pwsh
                };
                if rest.len() == 1 && rest[0].quoted {
                    self.script(&rest[0], kind);
                } else if !rest.is_empty() && rest[0].word.raw.starts_with('{') {
                    // read as a block already
                } else if !rest.is_empty() {
                    let name = rest.remove(0);
                    let end = rest.last().map_or(name.word.span.end, |a| a.word.span.end);
                    let span = name.word.span.start..end;
                    self.push(&name, &rest, None, span);
                }
            }
            "bash" | "sh" | "wsl" => {
                let dash_c = |a: &Arg| {
                    a.word
                        .text
                        .as_deref()
                        .is_some_and(|t| t.starts_with('-') && t.ends_with('c'))
                };
                let script = args.iter().position(dash_c).and_then(|k| args.get(k + 1));
                if let Some(a) = script {
                    self.script(a, Script::Sh);
                }
                self.push(&name, &args, Some(base), span);
            }
            _ => {
                let n = self.out.commands.len();
                let program = (base == "git").then_some("git"); // also `GIT`, `git.exe`
                self.push(&name, &args, program, span);
                let c = &self.out.commands[n];
                let found = access::from_command(c);
                self.out.accesses.extend(found);
                if base == "git" {
                    let text = self.src(self.out.commands[n].span.clone());
                    let w = Word {
                        text: None,
                        raw: format!("$({text})"),
                        span: self.out.commands[n].span.clone(),
                    };
                    return Some(vec![w]);
                }
            }
        }
        None
    }

    /// `& $git …`: the program behind the variable, or `$GIT` if only the
    /// name says it is git.
    fn program(&self, name: &mut Arg) {
        if let [v] = name.vals.as_slice()
            && let (Word { text: Some(t), .. }, _) = self.resolve(v)
        {
            name.word.text = Some(t);
            return;
        }
        let raw = shown(&name.word);
        let var = var_name(raw);
        let var = var.strip_prefix("env:").unwrap_or(&var).replace('_', "");
        if raw.starts_with('$') && GIT_VARS.contains(&var.as_str()) {
            name.word.raw = "$GIT".into(); // what `git_call` looks for
        }
    }

    fn push(&mut self, name: &Arg, args: &[Arg], program: Option<&str>, span: Span) {
        let mut argv = vec![name.word.clone()];
        if let Some(p) = program {
            argv[0].text = Some(p.to_string());
        }
        for a in args {
            // `git @arguments`, `git $arguments` with a known list
            let list = (a.splat || a.word.raw.starts_with('$'))
                .then(|| self.vars.get(&var_name(&a.word.raw)))
                .flatten();
            match list {
                Some(Some(v)) if a.splat || v.len() > 1 => {
                    argv.extend(v.iter().map(|w| Word {
                        span: a.word.span.clone(),
                        ..w.clone()
                    }));
                }
                _ => {
                    let mut w = a.word.clone();
                    // `$true` is passed to a program as `True`
                    for (var, value) in [("$true", "True"), ("$false", "False")] {
                        if w.raw.eq_ignore_ascii_case(var) {
                            w.text = Some(value.into());
                        }
                    }
                    argv.push(w);
                }
            }
        }
        self.out.commands.push(CommandCall {
            env: Vec::new(),
            argv,
            span,
            degraded: false,
            nested: self.nested,
            scopes: self.scopes.clone(),
            declaration: false,
        });
    }

    fn cmdlet(&mut self, usage: Use, base: &str, args: &[Arg]) {
        let p = Named::read(args);
        let mut paths: Vec<(&Arg, AccessMode)> = Vec::new();
        let named = p.path_args.iter().copied();
        let pos = p.pos_args.iter().copied();
        let has = |n: &str| p.switches.iter().any(|s| is_param(s, &[n]));
        match usage {
            Use::Paths(m) => paths.extend(named.chain(pos).map(|a| (a, m))),
            Use::First(m) => paths.extend(named.chain(pos).take(1).map(|a| (a, m))),
            Use::WriteOut => {
                let m = if has("append") || p.switches.iter().any(|s| s == "a") {
                    AccessMode::Append
                } else {
                    AccessMode::Write
                };
                paths.extend(named.chain(pos).take(1).map(|a| (a, m)));
            }
            Use::New => {
                let dir: Vec<&Arg> = named.chain(pos).collect();
                if let ([d], Some(n)) = (dir.as_slice(), p.named("name")) {
                    let parts = [d.vals.first().cloned().unwrap_or(d.word.clone()), n];
                    if let Some(w) = self.joined(&parts, d.word.span.clone()) {
                        let a = Arg {
                            vals: vec![w.clone()],
                            word: w,
                            quoted: true,
                            splat: false,
                        };
                        self.path(&a, AccessMode::Write, AccessVia::Cmd);
                        return;
                    }
                }
                let env = |a: &&Arg| !shown(&a.word).to_ascii_lowercase().starts_with("env:");
                let only = if base.starts_with('m') { usize::MAX } else { 1 };
                paths.extend(
                    dir.into_iter()
                        .filter(env)
                        .take(only)
                        .map(|a| (a, AccessMode::Write)),
                );
            }
            Use::Rename => {
                paths.extend(named.chain(pos).take(1).map(|a| (a, AccessMode::Move)));
            }
            Use::Transfer(m) => {
                let mut from: Vec<&Arg> = named.collect();
                let mut to: Vec<&Arg> = p.args_of("destination");
                let mut pos: Vec<&Arg> = pos.collect();
                if to.is_empty() && pos.len() + from.len() > 1 {
                    to.extend(pos.pop());
                }
                from.append(&mut pos);
                paths.extend(from.into_iter().map(|a| (a, m)));
                paths.extend(to.into_iter().map(|a| (a, AccessMode::Write)));
            }
            Use::Search => {
                let mut pos: Vec<&Arg> = pos.collect();
                let mut pat = p.all("pattern");
                if pat.is_empty() && !pos.is_empty() {
                    pat = pos.remove(0).vals.clone();
                }
                if !has("simplematch") {
                    self.patterns(&pat);
                }
                paths.extend(named.chain(pos).map(|a| (a, AccessMode::Read)));
            }
        }
        for (a, m) in paths {
            self.path(a, m, AccessVia::Cmd);
        }
    }

    /// `Start-Process git -ArgumentList 'clone', $url -WorkingDirectory x`.
    fn start_process(&mut self, args: &[Arg], span: Span) {
        let p = Named::read(args);
        let mut paths = p.path_args.iter().chain(&p.pos_args).copied();
        let Some(exe) = paths.next() else { return };
        let mut words: Vec<Word> = p.all("workingdirectory");
        if let Some(d) = words.first().cloned() {
            words = vec![
                Word {
                    text: Some("-C".into()),
                    raw: "-C".into(),
                    span: span.clone(),
                },
                d,
            ];
        }
        let mut list = p.all("argumentlist");
        list.extend(p.all("args"));
        list.extend(paths.next().map(|a| a.vals.clone()).unwrap_or_default());
        for w in list {
            match &w.text {
                // one string: Windows splits it
                Some(t) => words.extend(t.split_whitespace().map(|s| Word {
                    text: Some(s.trim_matches('"').to_string()),
                    raw: s.to_string(),
                    span: span.clone(),
                })),
                None => words.push(w),
            }
        }
        let mut name = Arg {
            vals: exe.vals.clone(),
            word: exe.word.clone(),
            quoted: false,
            splat: false,
        };
        if name.word.text.is_none() {
            self.program(&mut name);
        }
        let args: Vec<Arg> = words
            .into_iter()
            .map(|w| Arg {
                vals: Vec::new(),
                word: w,
                quoted: true,
                splat: false,
            })
            .collect();
        self.push(&name, &args, None, span.clone());
        // the words come from several places: all stand for the whole command
        if let Some(c) = self.out.commands.last_mut() {
            c.argv.iter_mut().for_each(|w| w.span = span.clone());
        }
    }

    /// Commands in a string that a shell runs.
    fn script(&mut self, a: &Arg, kind: Script) {
        let w = &a.word;
        if !a.quoted || w.span.len() < 2 || w.raw.contains("$(") || a.vals.len() != 1 {
            return;
        }
        let inner = w.span.start + 1..w.span.end - 1;
        let base = self.next_scope + 1;
        let mut scopes = self.scopes.clone();
        if !matches!(kind, Script::Same) {
            self.next_scope += 1;
            scopes.push(base);
        }
        match kind {
            Script::Same | Script::Pwsh => {
                let old = (self.i, self.end, self.nested, self.errors);
                let outer = std::mem::replace(&mut self.scopes, scopes);
                let strings = self.strings.len();
                (self.i, self.end, self.nested) = (inner.start, inner.end, true);
                self.statements(None);
                // `""` and escapes in the string can look like an open quote
                self.failed = false;
                (self.i, self.end, self.nested, self.errors) = old;
                self.scopes = outer;
                self.strings.truncate(strings);
            }
            Script::Cmd => {
                let (cmds, redirects) = lex::commands(self.t, inner);
                for mut c in cmds {
                    c.nested = true;
                    c.scopes = scopes.clone();
                    self.out.accesses.extend(access::from_command(&c));
                    self.out.commands.push(c);
                }
                let found = redirects.into_iter().filter_map(access::from_redirect);
                self.out.accesses.extend(found);
            }
            Script::Sh => {
                let (cmds, redirects, tests, _) = sh::commands(&self.t[inner.clone()]);
                let place = |s: &mut Span| *s = inner.start + s.start..inner.start + s.end;
                for mut c in cmds {
                    place(&mut c.span);
                    for w in c.argv.iter_mut().chain(c.env.iter_mut().map(|(_, w)| w)) {
                        place(&mut w.span);
                    }
                    let own = c.scopes.iter().map(|s| s + base);
                    self.next_scope = own.clone().fold(self.next_scope, u32::max);
                    c.scopes = scopes.iter().copied().chain(own).collect();
                    c.nested = true;
                    self.out.accesses.extend(access::from_command(&c));
                    self.out.commands.push(c);
                }
                for mut t in tests {
                    place(&mut t.target.span);
                    if t.op == "=~" {
                        self.out.matches.push(t.target);
                    } else {
                        self.out.accesses.extend(access::from_test(t));
                    }
                }
                for mut r in redirects {
                    place(&mut r.target.span);
                    self.out.accesses.extend(access::from_redirect(r));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Script {
    /// `Invoke-Expression`: this session.
    Same,
    Pwsh,
    Cmd,
    Sh,
}

/// A cmdlet's arguments by role.
struct Named<'a> {
    /// Values of `-Path`, `-LiteralPath`, `-FilePath`.
    path_args: Vec<&'a Arg>,
    pos_args: Vec<&'a Arg>,
    pos: Vec<Word>,
    /// Every other parameter with the argument after it.
    values: Vec<(String, &'a Arg)>,
    switches: Vec<String>,
}

impl<'a> Named<'a> {
    fn read(args: &'a [Arg]) -> Named<'a> {
        const LISTS: &[&str] = &[
            "pattern",
            "argumentlist",
            "destination",
            "newname",
            "name",
            "childpath",
            "additionalchildpath",
            "match",
            "cmatch",
            "notmatch",
            "cnotmatch",
            "typename",
        ];
        let mut out = Named {
            path_args: Vec::new(),
            pos_args: Vec::new(),
            pos: Vec::new(),
            values: Vec::new(),
            switches: Vec::new(),
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let raw = a.word.raw.as_str();
            let param = raw
                .strip_prefix('-')
                .filter(|r| !a.quoted && r.starts_with(|c: char| c.is_ascii_alphabetic()));
            let Some(param) = param else {
                out.pos_args.push(a);
                out.pos.extend(a.vals.iter().cloned());
                continue;
            };
            // `-Raw:$false` and `-Path:x` keep their value: no path is lost
            // that anyone writes this way
            let name = param
                .split(':')
                .next()
                .unwrap_or(param)
                .to_ascii_lowercase();
            if param.contains(':') && !param.ends_with(':') {
                out.switches.push(name);
            } else if is_param(&name, PATH_PARAMS) {
                out.path_args.extend(it.next());
            } else if is_param(&name, LISTS)
                || is_param(&name, VALUE_PARAMS)
                || SHORT_VALUE_PARAMS.contains(&name.as_str())
            {
                if let Some(v) = it.next() {
                    out.values.push((name, v));
                }
            } else {
                out.switches.push(name);
            }
        }
        out
    }

    /// First `n` path operands, named ones first.
    fn paths(&self, n: usize) -> Val {
        let all = self.path_args.iter().chain(&self.pos_args);
        let v: Vec<Word> = all.flat_map(|a| a.vals.clone()).take(n).collect();
        (!v.is_empty()).then_some(v)
    }

    fn args_of(&self, name: &str) -> Vec<&'a Arg> {
        self.values
            .iter()
            .filter(|(n, _)| is_param(n, &[name]))
            .map(|(_, a)| *a)
            .collect()
    }

    fn all(&self, name: &str) -> Vec<Word> {
        self.args_of(name)
            .into_iter()
            .flat_map(|a| a.vals.clone())
            .collect()
    }

    fn all_ref(&self, name: &str) -> &'a [Word] {
        self.args_of(name).first().map_or(&[], |a| &a.vals)
    }

    fn named(&self, name: &str) -> Option<Word> {
        self.all(name).into_iter().next()
    }
}

fn is_regex(ty: &str) -> bool {
    matches!(ty, "regex" | "text.regularexpressions.regex")
}

/// `$Script:GitDir`, `${gitDir}`, `@gitDir` → `gitdir`.
fn var_name(raw: &str) -> String {
    let n = raw
        .trim_start_matches(['$', '@', '{'])
        .trim_end_matches('}')
        .to_ascii_lowercase();
    for scope in ["script:", "global:", "local:", "private:"] {
        if let Some(r) = n.strip_prefix(scope) {
            return r.to_string();
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmds(t: &str) -> Vec<String> {
        analyze(t)
            .commands
            .iter()
            .map(|c| {
                let words = c.argv.iter().map(|w| w.text.as_deref().unwrap_or("<dyn>"));
                let env = c.env.iter().map(|(k, w)| format!(" {k}={}", w.display()));
                words.collect::<Vec<_>>().join(" ") + &env.collect::<String>()
            })
            .collect()
    }

    fn git(t: &str) -> Vec<String> {
        let all = cmds(t);
        all.into_iter().filter(|c| c.starts_with("git ")).collect()
    }

    /// `(mode, git path)` of every access inside a git dir.
    fn acc(t: &str) -> Vec<(AccessMode, String)> {
        let a = analyze(t).accesses;
        a.into_iter()
            .filter_map(|a| Some((a.mode, a.path.git_rel?)))
            .collect()
    }

    fn pats(t: &str) -> Vec<String> {
        let m = analyze(t).matches;
        m.iter().map(|w| t[w.span.clone()].to_string()).collect()
    }

    #[test]
    fn commands_and_expressions() {
        for (t, want) in [
            ("git init repo; GIT log", &["git init repo", "git log"][..]),
            ("& git init", &["git init"]),
            ("& 'C:\\Git\\git.exe' init 'a b'", &["git init a b"]),
            ("$x = git rev-parse HEAD", &["git rev-parse HEAD"]),
            (
                "if (git status) { git add . } else { git gc }",
                &["git status", "git add .", "git gc"],
            ),
            ("return git log", &["git log"]),
            (
                "$(git a).Trim(); @(git b).Count; \"x $(git c) y\"",
                &["git a", "git b", "git c"],
            ),
            (
                "git log | Where-Object { $_ } | git name-rev --stdin",
                &["git log", "git name-rev --stdin"],
            ),
            (
                "git fetch && git log || git gc",
                &["git fetch", "git log", "git gc"],
            ),
            (
                "git log `\n  --oneline `\r\n  -1\ngit gc",
                &["git log --oneline -1", "git gc"],
            ),
            (
                "foreach ($f in git ls-files) { git add $f }",
                &["git ls-files", "git add <dyn>"],
            ),
            (
                "function Get-X([string]$a = 'git') {\n git x\n}",
                &["git x"],
            ),
            (
                "try { git a } catch [X], [Y] { git b } finally { git c }",
                &["git a", "git b", "git c"],
            ),
            (
                "switch ($x) { 'a' { git a } default { git b } }",
                &["git a", "git b"],
            ),
            ("do { git a } while ($x -lt 3)\ngit b", &["git a", "git b"]),
            (
                "git log --format='%h' --since=\"1 day\"",
                &["git log --format=%h --since=1 day"],
            ),
            ("git log `\"a`\" a`tb it''s", &["git log \"a\" a\tb its"]),
            (
                "git --% log --format=\"%h\" $x | foo",
                &["git log --format=%h $x"],
            ),
            ("git log 2>&1 >$null", &["git log"]),
            ("git push origin a,b", &["git push origin a,b"]),
            // no command here
            (
                "'git init'; \"git init\"; $h = @{ git = 'init'; x = 'git' }",
                &[],
            ),
            (
                "# git a\n<# git b\ngit c #>\n@'\ngit d\n'@\n@\"\ngit e\n\"@\nWrite-Host git",
                &[],
            ),
            ("[git]::init('git x'); $git.init(); $a.git", &[]),
        ] {
            assert_eq!(git(t), want, "{t}");
        }
        let o = analyze("git init\n$x = 'a'");
        assert_eq!(
            (o.quality, o.commands[0].degraded),
            (ParseQuality::default(), false)
        );
    }

    #[test]
    fn here_strings_hold_commands_only_in_expansions() {
        let t = "$s = @\"\ngit a $(git b)\n\"\"@ '@ \"@\n\"@\ngit c";
        assert_eq!(git(t), ["git b", "git c"]);
        let parts = text_parts("$s = @'\n# x\n'@ # y\n<# z\n#>'q'").unwrap();
        assert_eq!(parts.strings, [5..14, 26..29]);
        assert_eq!(parts.comments, [15..18, 19..26]);
    }

    #[test]
    fn variables_stand_for_programs_and_lists() {
        assert_eq!(git("$g = 'git.exe'; & $g init"), ["git init"]);
        assert_eq!(
            git("$g = (Get-Command git).Source\n& $g init"),
            ["git init"]
        );
        assert_eq!(
            git("$a = @('init', '--bare')\ngit @a; git $a"),
            ["git init --bare"; 2]
        );
        // two values, or a caller's: unknown
        assert_eq!(git("$a = 'x'; $a = 'git'; & $a init"), [""; 0]);
        assert_eq!(git("param($a = 'git')\n& $a init"), [""; 0]);
        let o = analyze("param($GitPath = 'git')\n& $GitPath init");
        assert_eq!(o.commands[0].argv[0].raw, "$GIT");
        assert_eq!(git("$a = @('x'); $a += 'y'; git @a"), ["git <dyn>"]);
    }

    #[test]
    fn environment_and_directories() {
        assert_eq!(
            cmds("$env:GIT_DIR = 'x'; ${env:A} = \"b\"; Set-Item Env:C d; $env:E = $null"),
            [
                "export GIT_DIR=x",
                "export A=b",
                "export C=d",
                "export E=$null"
            ]
        );
        assert_eq!(
            cmds("[Environment]::SetEnvironmentVariable('GIT_DEFAULT_HASH', 'sha1')"),
            ["export GIT_DEFAULT_HASH=sha1"]
        );
        assert_eq!(
            cmds("Set-Location -Path repo; sl a; Push-Location (Join-Path a b); Pop-Location"),
            ["cd repo", "cd a", "pushd a/b", "join-path a b", "popd"]
        );
    }

    #[test]
    fn nested_scripts() {
        for (t, want) in [
            ("cmd /c git init a", "git init a"),
            ("cmd.exe /c \"cd x && git init a\"", "git init a"),
            ("pwsh -NoProfile -Command 'git init a'", "git init a"),
            ("Invoke-Expression \"git init $x\"", "git init <dyn>"),
            ("bash -c 'cd x; git init a'", "git init a"),
            (
                "Start-Process git -ArgumentList 'init', 'a' -Wait",
                "git init a",
            ),
            (
                "Start-Process -FilePath 'git' -Args \"init a\" -WorkingDirectory b",
                "git -C b init a",
            ),
            ("Measure-Command { git init a }", "git init a"),
        ] {
            let o = analyze(t);
            assert_eq!(git(t), [want], "{t}");
            assert!(
                o.commands.iter().all(|c| t.get(c.span.clone()).is_some()),
                "{t}"
            );
        }
        let o = analyze("bash -c 'git init a'");
        let c = o.commands.iter().find(|c| c.argv[0].is("git")).unwrap();
        assert_eq!(
            (&"bash -c 'git init a'"[c.span.clone()], c.scopes.len()),
            ("git init a", 1)
        );
    }

    #[test]
    fn file_accesses() {
        use AccessMode::*;
        for (t, mode, rel) in [
            ("Get-Content .git/HEAD", Read, "HEAD"),
            ("gc -Raw -LiteralPath \"$repo\\.git\\HEAD\"", Read, "HEAD"),
            (
                "(Get-Content -Path '.git\\refs\\heads\\x' -Encoding utf8).Trim()",
                Read,
                "refs/heads/x",
            ),
            ("if (Test-Path .git/ORIG_HEAD) { }", Exists, "ORIG_HEAD"),
            (
                "Test-Path \"$env:GIT_DIR/REVERT_HEAD\" -PathType Leaf",
                Exists,
                "REVERT_HEAD",
            ),
            ("'x' | Out-File .git/HEAD -Encoding ascii", Write, "HEAD"),
            (
                "'x' | Out-File -Append -FilePath .git/packed-refs",
                Append,
                "packed-refs",
            ),
            ("Set-Content -Path .git/HEAD -Value 'ref: x'", Write, "HEAD"),
            ("Set-Content .git/HEAD .git/x", Write, "HEAD"),
            (
                "Remove-Item -Recurse -Force .git/refs/tags",
                Delete,
                "refs/tags",
            ),
            ("rm -rf .git/refs/tags", Delete, "refs/tags"),
            ("Get-ChildItem .git/refs/heads -Recurse", List, "refs/heads"),
            ("Copy-Item .git/HEAD -Destination x", Read, "HEAD"),
            ("Move-Item x .git/HEAD", Write, "HEAD"),
            (
                "New-Item -Path .git/refs/heads -Name x",
                Write,
                "refs/heads/x",
            ),
            ("$sha > .git/refs/heads/x", Write, "refs/heads/x"),
            (
                "git rev-parse HEAD >> .git/refs/heads/x",
                Append,
                "refs/heads/x",
            ),
            (
                "[System.IO.File]::ReadAllText(\"$r/.git/HEAD\")",
                Read,
                "HEAD",
            ),
            (
                "[IO.File]::Exists((Join-Path $r '.git/ORIG_HEAD'))",
                Exists,
                "ORIG_HEAD",
            ),
            ("Get-Content (Join-Path $r '.git' 'HEAD')", Read, "HEAD"),
            (
                "Get-Content (Join-Path (git rev-parse --git-dir) HEAD)",
                Read,
                "HEAD",
            ),
            ("$d = git rev-parse --git-dir\ngc \"$d/HEAD\"", Read, "HEAD"),
            (
                "$d = (git rev-parse --git-dir).Trim()\ngc $d/HEAD",
                Read,
                "HEAD",
            ),
            (
                "$p = Join-Path -Path $r -ChildPath .git\n$h = \"$p\\HEAD\"\ngc $h",
                Read,
                "HEAD",
            ),
            ("grep x .git/HEAD", Read, "HEAD"),
        ] {
            assert_eq!(acc(t), [(mode, rel.to_string())], "{t}");
        }
        for t in [
            "Write-Host .git/HEAD",
            "$p = '.git/HEAD'",
            "'.git/HEAD' -eq $x",
            "param($p = '.git/HEAD'); gc $p",
            "$p = 'a'; $p = '.git/HEAD'; gc $p",
            "Select-String .git/HEAD notes.txt",
            "Set-Content notes.txt .git/HEAD",
        ] {
            assert_eq!(acc(t), [], "{t}");
        }
        assert!(analyze("$p = '.git/HEAD'; gc $p").accesses[0].degraded);
        let t = "Get-Content a, .git/HEAD";
        assert_eq!(&t[analyze(t).accesses[1].span.clone()], ".git/HEAD");
    }

    #[test]
    fn patterns() {
        for (t, want) in [
            ("$x -match '^a$'", "'^a$'"),
            ("if ($x -cnotmatch \"a\") { }", "\"a\""),
            ("$x -replace 'a', 'b'", "'a'"),
            ("git log | Select-String -Pattern 'a' -Quiet", "'a'"),
            ("sls 'a' file.txt", "'a'"),
            ("[regex]::Match($x, 'a')", "'a'"),
            ("[regex]$r = 'b'; [regex]'a'", "'a'"),
            ("param([ValidatePattern('a')][string]$x)", "'a'"),
            ("switch -Regex ($x) { 'a' { 'b' } }", "'a'"),
            ("$p = 'a'\n$y -match $p", "'a'"),
            ("$l | ? Name -Match 'a'", "'a'"),
            ("New-Object Regex 'a'", "'a'"),
            // one test
            (
                "$x -match 'a' -or ($x -match 'b')",
                "'a' -or ($x -match 'b'",
            ),
        ] {
            assert_eq!(pats(t), [want], "{t}");
        }
        for t in [
            "$x -like 'a'",
            "sls -SimpleMatch 'a' f",
            "Write-Host 'a'",
            "$x -eq 'a'",
        ] {
            assert_eq!(pats(t), [""; 0], "{t}");
        }
    }

    #[test]
    fn broken_text_is_marked_and_finishes() {
        for t in [
            "git init\n'open",
            "git init\n\"open $(git log",
            "git init\n@'\nopen",
        ] {
            let o = analyze(t);
            assert!(o.quality.errors > 0 && o.commands[0].degraded, "{t}");
            assert!(o.commands[0].argv[1].is("init"), "{t}");
        }
        let o = analyze("git init )\ngit log");
        assert_eq!(o.commands.len(), 2);
        assert!(o.commands[1].degraded);
        for piece in [
            "(",
            "{",
            "$(",
            "\"$(",
            "@{a=",
            "[",
            "$a=",
            "a(",
            "[a(",
            "$x[",
            "'",
            "\"",
            "@'\n",
            "`",
            "$a::b(",
            "iex '",
            "cmd /c \"",
            "é(",
            ",",
            "-match ",
            "<#",
            "if (",
            "function ",
            "&",
        ] {
            analyze(&piece.repeat(20_000));
            analyze(&(piece.repeat(50) + "é"));
        }
    }
}
