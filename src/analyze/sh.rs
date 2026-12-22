//! Shell regions through tree-sitter-bash (ADR-02, Spike 1).
//!
//! - One `TreeCursor` walk with path state on a stack: `Node::parent()` walks
//!   down from the root, so calling it per node is O(depth²) or worse.
//! - Copied word text is capped (O(n²) on deep `$( $( … ) )`).
//! - Error recovery is not statement-local: one bad line can wrap the whole
//!   program in ERROR. So "degraded" is decided per line: lines holding the
//!   stray tokens of an ERROR node (or a MISSING node) are marked; commands on
//!   marked lines are degraded, and marked lines without a command are re-read
//!   by the lexer.
//! - Nested scripts (`sh -c '…'`, `eval '…'`, heredocs fed to a shell) are
//!   re-parsed with included ranges, so offsets stay region offsets.
//! - zsh-only expansions (`${${x}:h}`, `${(f)x}`) are never valid bash, and one
//!   of them can turn the next hundred lines into a string. If a parse has
//!   errors, they are masked at the same length and the text is parsed again.
//! - Each parse has a time budget; a cancelled parse lexes the whole region.

use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use tree_sitter::{Node, ParseOptions, ParseState, Parser, Point, Range, Tree};

use super::{CommandCall, ParseQuality, Redirect, TestOp, Word, cap, lex};

const BUDGET: Duration = Duration::from_secs(2);
const MAX_WORD_DEPTH: usize = 64;
const MAX_NESTED: usize = 256;
const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "ash", "busybox"];
/// Children of an ERROR node that are whole statements (their own lines are fine).
const STATEMENTS: &[&str] = &[
    "command",
    "pipeline",
    "list",
    "redirected_statement",
    "subshell",
    "compound_statement",
    "if_statement",
    "while_statement",
    "for_statement",
    "c_style_for_statement",
    "case_statement",
    "function_definition",
    "declaration_command",
    "variable_assignment",
    "variable_assignments",
    "negated_command",
    "test_command",
    "unset_command",
    "comment",
    "ERROR",
];

thread_local! {
    static PARSER: RefCell<Parser> = RefCell::new(new_parser());
}

fn new_parser() -> Parser {
    let mut p = Parser::new();
    p.set_language(&tree_sitter_bash::LANGUAGE.into())
        .expect("tree-sitter-bash ABI compatible with tree-sitter");
    p
}

type Out = (Vec<CommandCall>, Vec<Redirect>, Vec<TestOp>, ParseQuality);

pub(super) fn commands(text: &str) -> Out {
    PARSER.with_borrow_mut(|p| commands_with(p, text))
}

fn commands_with(p: &mut Parser, text: &str) -> Out {
    let src = text.as_bytes();
    let lines = Lines::new(src);
    let mut st = State {
        err_lines: vec![false; lines.count()],
        ..State::default()
    };
    match parse(p, src, &[], BUDGET) {
        Some(mut tree) => {
            let mut code = Cow::Borrowed(src);
            if tree.root_node().has_error()
                && let Some(masked) = mask_zsh(src)
                && let Some(t) = parse(p, &masked, &[], BUDGET)
            {
                (tree, code) = (t, Cow::Owned(masked));
            }
            collect(p, (src, &code), &lines, &tree, &[], false, &mut st);
        }
        None => {
            let (cmds, redirects) = lex::commands(text, 0..text.len());
            let q = ParseQuality {
                cancelled: true,
                lexed: cmds.len(),
                errors: 0,
            };
            return (cmds, redirects, Vec::new(), q);
        }
    }
    let mut quality = ParseQuality {
        errors: st.errors,
        cancelled: st.cancelled,
        lexed: 0,
    };
    // Degrade per line; lex marked lines no command covers.
    let mut covered = vec![false; lines.count()];
    for c in &mut st.cmds {
        let (a, b) = (
            lines.of(c.span.start),
            lines.of(c.span.end.saturating_sub(1).max(c.span.start)),
        );
        c.degraded |= st.err_lines[a..=b].iter().any(|&e| e);
        covered[a..=b].iter_mut().for_each(|x| *x = true);
    }
    for r in &mut st.redirects {
        r.degraded |= st.err_lines[lines.of(r.target.span.start)];
    }
    let mut l = 0;
    while l < lines.count() {
        if !st.err_lines[l] || covered[l] {
            l += 1;
            continue;
        }
        let first = l;
        while l < lines.count() && st.err_lines[l] && !covered[l] {
            l += 1;
        }
        let range = lines.start(first)..lines.start(l).min(src.len());
        let (cmds, redirects) = lex::commands(text, range);
        quality.lexed += cmds.len();
        st.cmds.extend(cmds);
        st.redirects.extend(redirects);
    }
    st.cmds.sort_by_key(|c| c.span.start);
    st.redirects.sort_by_key(|r| r.target.span.start);
    (st.cmds, st.redirects, st.tests, quality)
}

#[derive(Default)]
struct State {
    cmds: Vec<CommandCall>,
    redirects: Vec<Redirect>,
    tests: Vec<TestOp>,
    errors: usize,
    cancelled: bool,
    err_lines: Vec<bool>,
    next_scope: u32,
    nested: usize,
}

/// Line starts of the region (split on `\n`).
struct Lines(Vec<usize>, usize);

impl Lines {
    fn new(src: &[u8]) -> Lines {
        let mut v = vec![0];
        v.extend(
            src.iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(i, _)| i + 1),
        );
        if v.len() > 1 && *v.last().unwrap() == src.len() {
            v.pop(); // trailing newline: no empty last line
        }
        Lines(v, src.len())
    }
    fn count(&self) -> usize {
        self.0.len()
    }
    fn of(&self, byte: usize) -> usize {
        self.0.partition_point(|&s| s <= byte).saturating_sub(1)
    }
    fn start(&self, line: usize) -> usize {
        self.0.get(line).copied().unwrap_or(self.1)
    }
    fn mark(&self, marks: &mut [bool], from: usize, to: usize) {
        let (a, b) = (self.of(from), self.of(to.saturating_sub(1).max(from)));
        marks[a..=b].iter_mut().for_each(|m| *m = true);
    }
}

/// Parse with a wall-clock budget (T3). `ranges` restricts parsing to parts of
/// `src` while keeping offsets.
fn parse(p: &mut Parser, src: &[u8], ranges: &[Range], budget: Duration) -> Option<Tree> {
    if p.set_included_ranges(ranges).is_err() {
        return None;
    }
    let start = Instant::now();
    let mut progress = |_: &ParseState| {
        if start.elapsed() > budget {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let len = src.len();
    let tree = p.parse_with_options(
        &mut |i, _| if i < len { &src[i..] } else { &[][..] },
        None,
        Some(ParseOptions::new().progress_callback(&mut progress)),
    );
    if tree.is_none() {
        p.reset(); // a halted parse resumes on the next call unless reset
    }
    let _ = p.set_included_ranges(&[]);
    tree
}

/// `src` with zsh-only `${…}` expansions on one line replaced by `${ZZZ}` of
/// the same length (`ZZ$(cmd)Z` if they run commands). None: nothing to mask.
fn mask_zsh(src: &[u8]) -> Option<Vec<u8>> {
    const MARKS: &[&[u8]] = &[b"${(", b"${${", b"${$(", b"[("];
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    while i + 1 < src.len() {
        if src[i] == b'\\' {
            i += 2;
            continue;
        }
        if !src[i..].starts_with(b"${") {
            i += 1;
            continue;
        }
        let Some(end) = closing(src, i + 1) else {
            i += 2;
            continue;
        };
        let exp = &src[i..end];
        if !MARKS.iter().any(|m| exp.windows(m.len()).any(|w| w == *m)) {
            i += 2; // look inside too
            continue;
        }
        let out = out.get_or_insert_with(|| src.to_vec());
        if exp.windows(2).any(|w| w == b"$(") {
            let mut k = i;
            while k < end {
                match closing(src, k + 1).filter(|_| src[k..].starts_with(b"$(")) {
                    Some(e) => k = e,
                    None => {
                        out[k] = b'Z';
                        k += 1;
                    }
                }
            }
        } else {
            out[i + 2..end - 1].fill(b'Z');
        }
        i = end;
    }
    out
}

/// End of the bracket pair opening at `open`: same line, at most 512 bytes on.
fn closing(src: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &c) in src.iter().enumerate().skip(open).take(512) {
        match c {
            b'{' | b'(' => depth += 1,
            b'}' | b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(k + 1);
                }
            }
            b'\n' => return None,
            _ if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

fn point_at(src: &[u8], byte: usize) -> Point {
    let before = &src[..byte];
    let row = before.iter().filter(|&&b| b == b'\n').count();
    let col = byte
        - before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |p| p + 1);
    Point { row, column: col }
}

fn range_of(src: &[u8], start: usize, end: usize) -> Range {
    Range {
        start_byte: start,
        end_byte: end,
        start_point: point_at(src, start),
        end_point: point_at(src, end),
    }
}

fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    n.utf8_text(src).unwrap_or("\u{FFFD}")
}

fn unescape_word(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next()
                && n != '\n'
            {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unescape_dq(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && matches!(it.peek(), Some('"' | '\\' | '$' | '`')) {
            out.push(it.next().unwrap_or('\\'));
        } else if c == '\\' && it.peek() == Some(&'\n') {
            it.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Static value of a word-like node, or None if it contains expansions.
fn static_text(n: Node, src: &[u8], depth: usize) -> Option<String> {
    if depth > MAX_WORD_DEPTH {
        return None;
    }
    match n.kind() {
        "word" | "number" | "variable_name" => Some(unescape_word(text(n, src))),
        "raw_string" => {
            let t = text(n, src);
            Some(
                t.get(1..t.len().saturating_sub(1))
                    .unwrap_or("")
                    .to_string(),
            )
        }
        "ansi_c_string" => None,
        "string" => {
            let mut out = String::new();
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                match child.kind() {
                    "string_content" => out.push_str(&unescape_dq(text(child, src))),
                    _ => return None,
                }
            }
            Some(out)
        }
        "concatenation" | "command_name" => {
            let mut out = String::new();
            let mut c = n.walk();
            for child in n.children(&mut c) {
                out.push_str(&static_text(child, src, depth + 1)?);
            }
            Some(out)
        }
        _ => None,
    }
}

fn word(n: Node, src: &[u8]) -> Word {
    Word {
        text: static_text(n, src, 0),
        raw: cap(text(n, src), 256),
        span: n.start_byte()..n.end_byte(),
    }
}

fn assignment(ch: Node, src: &[u8]) -> (String, Word) {
    let name = ch
        .child_by_field_name("name")
        .map(|x| text(x, src).to_string())
        .unwrap_or_default();
    let val = ch.child_by_field_name("value").map_or(
        Word {
            text: Some(String::new()),
            raw: String::new(),
            span: ch.end_byte()..ch.end_byte(),
        },
        |x| word(x, src),
    );
    (name, val)
}

fn collect(
    p: &mut Parser,
    (src, code): (&[u8], &[u8]), // text as written, and as parsed (`mask_zsh`)
    lines: &Lines,
    tree: &Tree,
    base_scopes: &[u32],
    nested: bool,
    st: &mut State,
) {
    let mut todo: Vec<(Range, Vec<u32>)> = Vec::new();
    let mut scopes: Vec<u32> = base_scopes.to_vec();
    let mut cur = tree.walk();
    // Per ancestor on the cursor path: did it open a scope?
    let mut path: Vec<bool> = Vec::new();
    'walk: loop {
        let n = cur.node();
        let mut descend = true;
        match n.kind() {
            "comment" => descend = false,
            "ERROR" => {
                st.errors += 1;
                let mut c = n.walk();
                let mut any = false;
                for ch in n.children(&mut c) {
                    if !STATEMENTS.contains(&ch.kind()) {
                        lines.mark(&mut st.err_lines, ch.start_byte(), ch.end_byte());
                        any = true;
                    }
                }
                if !any {
                    lines.mark(&mut st.err_lines, n.start_byte(), n.start_byte() + 1);
                }
            }
            _ if n.is_missing() => {
                st.errors += 1;
                lines.mark(&mut st.err_lines, n.start_byte(), n.start_byte() + 1);
            }
            "command" => {
                let mut env = Vec::new();
                let mut c = n.walk();
                for ch in n.named_children(&mut c) {
                    if ch.kind() == "variable_assignment" {
                        env.push(assignment(ch, src));
                    }
                }
                let mut argv = Vec::new();
                if let Some(name) = n.child_by_field_name("name") {
                    argv.push(word(name, src));
                }
                let mut c = n.walk();
                for a in n.children_by_field_name("argument", &mut c) {
                    argv.push(word(a, src));
                }
                if let Some(r) = nested_script(&argv, src) {
                    // `sh -c` runs a new shell: its own scope
                    let mut inner = scopes.clone();
                    inner.push(new_scope(st));
                    todo.push((r, inner));
                }
                st.cmds.push(CommandCall {
                    env,
                    argv,
                    span: n.start_byte()..n.end_byte(),
                    degraded: n.has_error(),
                    nested,
                    scopes: scopes.clone(),
                    declaration: false,
                });
            }
            "declaration_command" => {
                let mut env = Vec::new();
                let mut argv = vec![Word {
                    text: n.child(0).map(|k| text(k, src).to_string()),
                    raw: n
                        .child(0)
                        .map(|k| text(k, src).to_string())
                        .unwrap_or_default(),
                    span: n.start_byte()..n.child(0).map_or(n.start_byte(), |k| k.end_byte()),
                }];
                let mut c = n.walk();
                for ch in n.named_children(&mut c) {
                    if ch.kind() == "variable_assignment" {
                        env.push(assignment(ch, src));
                    } else {
                        argv.push(word(ch, src));
                    }
                }
                st.cmds.push(CommandCall {
                    env,
                    argv,
                    span: n.start_byte()..n.end_byte(),
                    degraded: n.has_error(),
                    nested,
                    scopes: scopes.clone(),
                    declaration: true,
                });
            }
            "file_redirect" => {
                let mut op = String::new();
                let mut c = n.walk();
                for ch in n.children(&mut c) {
                    if !ch.is_named() {
                        op.push_str(text(ch, src));
                    }
                }
                if let Some(dst) = n.child_by_field_name("destination") {
                    st.redirects.push(Redirect {
                        op,
                        target: word(dst, src),
                        degraded: n.has_error(),
                    });
                }
            }
            "heredoc_redirect" => {
                // Does the heredoc feed a shell? (one parent() per heredoc)
                let feeds_shell = n
                    .parent()
                    .and_then(|p| p.child_by_field_name("body"))
                    .filter(|b| b.kind() == "command")
                    .and_then(|b| b.child_by_field_name("name"))
                    .and_then(|nm| static_text(nm, src, 0))
                    .is_some_and(|nm| SHELLS.contains(&base(&nm)) || nm == "ssh");
                if feeds_shell {
                    let mut c = n.walk();
                    if let Some(body) = n.children(&mut c).find(|c| c.kind() == "heredoc_body") {
                        let mut inner = scopes.clone();
                        inner.push(new_scope(st));
                        todo.push((range_of(src, body.start_byte(), body.end_byte()), inner));
                    }
                }
            }
            "binary_expression" => {
                if let Some(op) = n.child_by_field_name("operator")
                    && op.kind() == "=~"
                    && let Some(re) = n.child_by_field_name("right")
                {
                    st.tests.push(TestOp {
                        op: "=~".into(),
                        target: word(re, src),
                        degraded: n.has_error(),
                    });
                }
            }
            "unary_expression" => {
                if let Some(op) = n.child_by_field_name("operator")
                    && op.kind() == "test_operator"
                    && let Some(arg) = op.next_named_sibling()
                {
                    st.tests.push(TestOp {
                        op: text(op, src).to_string(),
                        target: word(arg, src),
                        degraded: n.has_error(),
                    });
                }
            }
            _ => {}
        }
        if descend && cur.goto_first_child() {
            let opens = matches!(
                n.kind(),
                "subshell" | "command_substitution" | "process_substitution"
            );
            if opens {
                let id = new_scope(st);
                scopes.push(id);
            }
            path.push(opens);
            continue;
        }
        loop {
            if cur.goto_next_sibling() {
                continue 'walk;
            }
            if !cur.goto_parent() {
                break 'walk;
            }
            if path.pop().unwrap_or(false) {
                scopes.pop();
            }
        }
    }
    for (r, sc) in todo {
        if st.nested >= MAX_NESTED {
            break;
        }
        st.nested += 1;
        match parse(p, code, &[r], BUDGET) {
            Some(t) => collect(p, (src, code), lines, &t, &sc, true, st),
            None => st.cancelled = true,
        }
    }
}

fn new_scope(st: &mut State) -> u32 {
    st.next_scope += 1;
    st.next_scope
}

fn base(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

/// `sh -c '…'`, `bash -lc "…"`, `eval '…'`; the shell may sit anywhere in
/// argv (`docker run img sh -c …`, `kubectl exec p -- bash -c …`). Only quoted
/// literal scripts are re-parsed.
fn nested_script(argv: &[Word], src: &[u8]) -> Option<Range> {
    let names: Vec<Option<&str>> = argv.iter().map(|w| w.text.as_deref()).collect();
    let is_c = |a: &Option<&str>| {
        a.is_some_and(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))
    };
    let i = if names.first() == Some(&Some("eval")) && argv.len() == 2 {
        1
    } else {
        let s = names
            .iter()
            .position(|a| a.is_some_and(|a| SHELLS.contains(&base(a))))?;
        s + 1 + names[s + 1..].iter().position(is_c)? + 1
    };
    let w = argv.get(i)?;
    let quoted = w.raw.starts_with('\'') || w.raw.starts_with('"');
    (quoted && w.span.len() >= 2).then(|| range_of(src, w.span.start + 1, w.span.end - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str) -> Out {
        commands(t)
    }

    fn names(o: &Out) -> Vec<String> {
        o.0.iter()
            .map(|c| {
                c.argv
                    .iter()
                    .map(|w| w.text.clone().unwrap_or_else(|| "<dyn>".into()))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    #[test]
    fn commands_env_redirects_tests() {
        let t =
            "GIT_DIR=x git log >out 2>&1\nif [ -f .git/HEAD ]; then cat <in; fi\nexport A=1 B\n";
        let o = run(t);
        assert_eq!(names(&o), ["git log", "cat", "export B"]);
        assert_eq!(o.0[0].env[0].0, "GIT_DIR");
        assert_eq!(o.0[2].env[0].0, "A");
        assert!(o.0[2].declaration);
        let r: Vec<_> =
            o.1.iter()
                .map(|r| (r.op.as_str(), r.target.display()))
                .collect();
        assert_eq!(r, [(">", "out"), (">&", "1"), ("<", "in")]);
        assert_eq!(o.2[0].op, "-f");
        assert_eq!(o.2[0].target.display(), ".git/HEAD");
        assert_eq!(o.3, ParseQuality::default());
    }

    #[test]
    fn zsh_expansions_do_not_swallow_the_file() {
        let t = concat!(
            "export ZSH=\"${${(%):-%x}:a:h}\"\n",
            "git log\n",
            "read -r x < \"$gitdir/HEAD\"\n",
            "a=(\"${(@f)$(git branch)}\")\n",
            "b=\"${a[(r)* ${(b)ref}]%% *}\"\n",
            "git gc\n",
        );
        let o = run(t);
        let n = names(&o);
        for want in ["git log", "git branch", "git gc"] {
            assert!(n.contains(&want.to_string()), "{want} in {n:?}");
        }
        assert_eq!(o.1[0].target.raw, "\"$gitdir/HEAD\"");
        // the text shown is the text written, and it stays unknown
        let zsh = &o.0[0].env[0].1;
        assert_eq!(zsh.raw, "\"${${(%):-%x}:a:h}\"");
        assert_eq!(zsh.text, None);
        assert_eq!(mask_zsh(b"echo ${a} \\${(x)} ${b:-$(git x)}"), None);
        assert_eq!(mask_zsh(b"${(f)$(x)}"), Some(b"ZZZZZ$(x)Z".to_vec()));
    }

    #[test]
    fn nested_scripts_keep_region_offsets() {
        let t = "docker run img sh -c 'git init a && git -C a log'\nbash <<EOF\ngit fetch\nEOF\neval \"git gc\"\n";
        let o = run(t);
        let n = names(&o);
        for want in ["git init a", "git -C a log", "git fetch", "git gc"] {
            assert!(n.contains(&want.to_string()), "{want} in {n:?}");
        }
        let gc =
            o.0.iter()
                .find(|c| c.argv.first().is_some_and(|w| w.is("git")) && c.argv[1].is("gc"))
                .unwrap();
        assert_eq!(&t[gc.span.clone()], "git gc");
        assert!(gc.nested);
        let init =
            o.0.iter()
                .find(|c| c.argv.len() > 1 && c.argv[1].is("init"))
                .unwrap();
        assert!(!init.scopes.is_empty(), "sh -c is its own scope");
    }

    #[test]
    fn subshell_scopes() {
        let o = run("cd a\n(cd b; git init)\ngit log\nx=$(cd c && git rev-parse HEAD)\n");
        let sc: Vec<_> = o.0.iter().map(|c| c.scopes.len()).collect();
        assert_eq!(sc, [0, 1, 1, 0, 1, 1]);
    }

    #[test]
    fn errors_degrade_only_their_lines_and_get_lexed() {
        let t = "git init ok\nfoo ) bar\ngit whatchanged\n";
        let o = run(t);
        assert!(o.3.errors > 0);
        let git: Vec<_> =
            o.0.iter()
                .filter(|c| c.argv[0].is("git"))
                .map(|c| c.degraded)
                .collect();
        assert_eq!(git, [false, false], "{:?}", names(&o));
    }

    #[test]
    fn unterminated_quote_degrades_following_lines() {
        let t = "git init a\necho \"oops\ngit push origin master\n";
        let o = run(t);
        let push = o.0.iter().find(|c| c.argv.iter().any(|w| w.is("push")));
        // either swallowed into the string (no command) or lexed as degraded
        assert!(push.is_none_or(|c| c.degraded));
        assert!(!o.0[0].degraded);
    }

    #[test]
    fn pathological_inputs_finish() {
        let deep = "$(".repeat(5000) + "git init" + &")".repeat(5000);
        let o = run(&deep);
        assert!(!o.0.is_empty() || o.3.cancelled || o.3.errors > 0);
        let junk: String = (0..20000)
            .map(|i| if i % 7 == 0 { '"' } else { '(' })
            .collect();
        let _ = run(&junk);
    }
}
