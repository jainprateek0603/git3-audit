//! Spike 1: can tree-sitter 0.27 + tree-sitter-bash 0.25 give the shell facts
//! that docs/04-architecture.md §6.3 needs, with exact spans?
//!
//! Throwaway code. Modes:
//!   spike-sh-ast dump FILE...      print commands, git calls, redirects, tests, errors
//!   spike-sh-ast corpus DIR...     parse every shell file found, report error rate + speed
//!   spike-sh-ast stress            pathological inputs, cancellation, timings

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tree_sitter::{Node, ParseOptions, ParseState, Parser, Point, Range, Tree};

// ---------------------------------------------------------------- parsing

fn new_parser() -> Parser {
    let mut p = Parser::new();
    p.set_language(&tree_sitter_bash::LANGUAGE.into())
        .expect("tree-sitter-bash ABI compatible with tree-sitter");
    p
}

/// Parse with a wall-clock budget (T3). `ranges` restricts parsing to parts of
/// `src` while keeping file offsets (used for nested regions).
fn parse(p: &mut Parser, src: &[u8], ranges: &[Range], budget: Duration) -> Option<Tree> {
    p.set_included_ranges(ranges)
        .expect("ranges sorted, non-overlapping");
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
        // A halted parse resumes on the next call unless reset.
        p.reset();
    }
    p.set_included_ranges(&[]).unwrap();
    tree
}

/// tree-sitter point (row, byte column; rows split on '\n' only).
fn point_at(src: &[u8], byte: usize) -> Point {
    let before = &src[..byte];
    let row = before.iter().filter(|&&b| b == b'\n').count();
    let line_start = before
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    Point::new(row, byte - line_start)
}

fn range_of(src: &[u8], start: usize, end: usize) -> Range {
    Range {
        start_byte: start,
        end_byte: end,
        start_point: point_at(src, start),
        end_point: point_at(src, end),
    }
}

/// Length-preserving: `${{ expr }}` → `_GHAEXPR____…` (newlines kept).
fn normalise_gha(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find("${{") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(j) = tail.find("}}") else {
            out.push_str(tail);
            return out;
        };
        let expr = &tail[..j + 2];
        let mut fill = String::from("_GHAEXPR");
        for (k, c) in expr.chars().enumerate() {
            if k >= fill.len() {
                fill.push(if c == '\n' { '\n' } else { '_' });
            }
        }
        // multi-byte chars: pad to same byte length
        while fill.len() < expr.len() {
            fill.push('_');
        }
        fill.truncate(expr.len());
        out.push_str(&fill);
        rest = &tail[j + 2..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- line index

/// LF, CRLF and lone CR are terminators; columns are 1-based code points.
struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(src: &[u8]) -> Self {
        let mut starts = vec![0];
        let mut i = 0;
        while i < src.len() {
            match src[i] {
                b'\n' => starts.push(i + 1),
                b'\r' if src.get(i + 1) == Some(&b'\n') => {
                    starts.push(i + 2);
                    i += 1;
                }
                b'\r' => starts.push(i + 1),
                _ => {}
            }
            i += 1;
        }
        Self { starts }
    }

    fn line_col(&self, src: &[u8], byte: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|&s| s <= byte) - 1;
        let col = String::from_utf8_lossy(&src[self.starts[line]..byte])
            .chars()
            .count();
        (line + 1, col + 1)
    }
}

// ---------------------------------------------------------------- facts

#[derive(Debug, Clone)]
struct Word {
    /// Static value after quote removal; `None` when it depends on expansion.
    text: Option<String>,
    raw: String,
    start: usize,
    end: usize,
}

#[derive(Debug)]
struct Cmd {
    env: Vec<(String, Word)>,
    argv: Vec<Word>,
    start: usize,
    degraded: bool,
    /// Byte offset of the region this came from (0 = top level).
    nested: bool,
}

#[derive(Debug)]
struct Redirect {
    op: String,
    target: Word,
    degraded: bool,
}

#[derive(Debug)]
struct TestAccess {
    op: String,
    target: Word,
}

#[derive(Debug)]
struct GitCall {
    start: usize,
    env: Vec<(String, Option<String>)>,
    globals: Vec<String>,
    sub: Option<String>,
    args: Vec<Option<String>>,
    dynamic_exe: bool,
    degraded: bool,
    nested: bool,
}

#[derive(Debug, Default)]
struct Facts {
    cmds: Vec<Cmd>,
    redirects: Vec<Redirect>,
    tests: Vec<TestAccess>,
    errors: Vec<(usize, usize, &'static str)>,
    nested_regions: usize,
    cancelled: bool,
}

const MAX_WORD_DEPTH: usize = 64;

fn text<'a>(n: Node, src: &'a [u8]) -> &'a str {
    n.utf8_text(src).unwrap_or("\u{FFFD}")
}

fn unescape_word(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(n) = it.next() {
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
            out.push(it.next().unwrap());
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
        "word" | "number" => Some(unescape_word(text(n, src))),
        "raw_string" => {
            let t = text(n, src);
            Some(t[1..t.len().saturating_sub(1).max(1)].to_string())
        }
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
        // Cap: copying whole nested words is O(n²) on deep `$( $( … ) )`.
        raw: {
            let t = text(n, src);
            // `floor_char_boundary` is 1.91+; MSRV is 1.90.
            let mut cut = t.len().min(256);
            while !t.is_char_boundary(cut) {
                cut -= 1;
            }
            t[..cut].to_string()
        },
        start: n.start_byte(),
        end: n.end_byte(),
    }
}

/// Never call `Node::parent()` in hot paths: tree-sitter computes it by walking
/// down from the root, so per-node parent chains are O(depth²).
fn degraded_at(n: Node, err_above: usize) -> bool {
    err_above > 0 || n.has_error()
}

const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "ksh", "ash", "busybox"];

/// Collect facts from `tree`. Nested shell regions (`sh -c '…'`, `eval '…'`,
/// heredocs fed to a shell) are re-parsed with included ranges so their spans
/// stay file offsets.
fn collect(
    p: &mut Parser,
    src: &[u8],
    tree: &Tree,
    nested: bool,
    facts: &mut Facts,
    budget: Duration,
) {
    let mut todo: Vec<Range> = Vec::new();
    let mut cur = tree.walk();
    // ERROR flags of the ancestors on the cursor's path, and how many are set.
    let mut err_path: Vec<bool> = Vec::new();
    let mut err_above = 0usize;
    'walk: loop {
        let n = cur.node();
        let mut descend = true;
        match n.kind() {
            "comment" => descend = false,
            "ERROR" => facts.errors.push((n.start_byte(), n.end_byte(), "ERROR")),
            _ if n.is_missing() => facts.errors.push((n.start_byte(), n.end_byte(), "MISSING")),
            "command" => {
                let mut c = n.walk();
                let mut env = Vec::new();
                for ch in n.named_children(&mut c) {
                    if ch.kind() == "variable_assignment" {
                        let name = ch
                            .child_by_field_name("name")
                            .map(|x| text(x, src).to_string());
                        let val = ch
                            .child_by_field_name("value")
                            .map(|x| word(x, src))
                            .unwrap_or(Word {
                                text: Some(String::new()),
                                raw: String::new(),
                                start: ch.end_byte(),
                                end: ch.end_byte(),
                            });
                        env.push((name.unwrap_or_default(), val));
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
                let degraded = degraded_at(n, err_above);
                // nested shell strings: sh -c '…', bash -lc "…", eval '…'
                // The shell may sit anywhere: `docker run img sh -c …`, `kubectl exec p -- bash -c …`.
                let names: Vec<Option<&str>> = argv.iter().map(|w| w.text.as_deref()).collect();
                let is_c = |a: &Option<&str>| {
                    a.is_some_and(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))
                };
                let script_arg = if names.first() == Some(&Some("eval")) && argv.len() == 2 {
                    Some(1)
                } else {
                    names
                        .iter()
                        .position(|a| a.is_some_and(|a| SHELLS.contains(&a)))
                        .and_then(|s| names[s + 1..].iter().position(is_c).map(|k| s + 1 + k + 1))
                };
                if let Some(i) = script_arg
                    && let Some(w) = argv.get(i)
                    && (w.raw.starts_with('\'') || w.raw.starts_with('"'))
                    && w.end - w.start >= 2
                {
                    todo.push(range_of(src, w.start + 1, w.end - 1));
                }
                facts.cmds.push(Cmd {
                    env,
                    argv,
                    start: n.start_byte(),
                    degraded,
                    nested,
                });
            }
            "declaration_command" => {
                // export A=B → env set (recorded as a pseudo command for the spike)
                let mut c = n.walk();
                let mut argv = vec![Word {
                    text: n.child(0).map(|k| text(k, src).to_string()),
                    raw: String::new(),
                    start: n.start_byte(),
                    end: n.start_byte(),
                }];
                for ch in n.named_children(&mut c) {
                    argv.push(word(ch, src));
                }
                facts.cmds.push(Cmd {
                    env: vec![],
                    argv,
                    start: n.start_byte(),
                    degraded: degraded_at(n, err_above),
                    nested,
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
                if let Some(d) = n.child_by_field_name("descriptor") {
                    op.insert_str(0, text(d, src));
                }
                if let Some(dst) = n.child_by_field_name("destination") {
                    facts.redirects.push(Redirect {
                        op,
                        target: word(dst, src),
                        degraded: degraded_at(n, err_above),
                    });
                }
            }
            "heredoc_redirect" => {
                // Does the heredoc feed a shell? Look at the statement's command.
                let feeds_shell = n
                    .parent()
                    .and_then(|p| p.child_by_field_name("body"))
                    .filter(|b| b.kind() == "command")
                    .and_then(|b| b.child_by_field_name("name"))
                    .and_then(|nm| static_text(nm, src, 0))
                    .is_some_and(|nm| SHELLS.contains(&nm.as_str()) || nm == "ssh");
                if feeds_shell {
                    let mut c = n.walk();
                    if let Some(body) = n.children(&mut c).find(|c| c.kind() == "heredoc_body") {
                        todo.push(range_of(src, body.start_byte(), body.end_byte()));
                    }
                }
            }
            "unary_expression" => {
                if let Some(op) = n.child_by_field_name("operator")
                    && op.kind() == "test_operator"
                    && let Some(arg) = op.next_named_sibling()
                {
                    facts.tests.push(TestAccess {
                        op: text(op, src).to_string(),
                        target: word(arg, src),
                    });
                }
            }
            _ => {}
        }
        if descend && cur.goto_first_child() {
            err_path.push(n.is_error());
            err_above += usize::from(n.is_error());
            continue;
        }
        loop {
            if cur.goto_next_sibling() {
                continue 'walk;
            }
            if !cur.goto_parent() {
                break 'walk;
            }
            err_above -= usize::from(err_path.pop().unwrap_or(false));
        }
    }
    for r in todo {
        facts.nested_regions += 1;
        match parse(p, src, &[r], budget) {
            Some(t) => collect(p, src, &t, true, facts, budget),
            None => facts.cancelled = true,
        }
    }
}

fn facts_for(src: &[u8], budget: Duration) -> Facts {
    let mut p = new_parser();
    let mut facts = Facts::default();
    match parse(&mut p, src, &[], budget) {
        Some(t) => collect(&mut p, src, &t, false, &mut facts, budget),
        None => facts.cancelled = true,
    }
    facts.cmds.sort_by_key(|c| c.start);
    facts
}

// ---------------------------------------------------------------- git calls

fn is_git_exe(s: &str) -> bool {
    let base = s.rsplit(['/', '\\']).next().unwrap_or(s);
    base == "git" || base.eq_ignore_ascii_case("git.exe")
}

/// Skip `n` option words where `takes_arg` lists options that consume the next word.
fn skip_opts(argv: &[Word], mut i: usize, takes_arg: &[&str]) -> usize {
    while let Some(Some(a)) = argv.get(i).map(|w| w.text.as_deref()) {
        if a == "--" {
            return i + 1;
        }
        if !a.starts_with('-') || a == "-" {
            break;
        }
        i += if takes_arg.contains(&a) { 2 } else { 1 };
    }
    i
}

fn git_call(cmd: &Cmd) -> Option<GitCall> {
    let argv = &cmd.argv;
    let mut env: Vec<(String, Option<String>)> = cmd
        .env
        .iter()
        .map(|(k, v)| (k.clone(), v.text.clone()))
        .collect();
    let mut i = 0;
    loop {
        let w = argv.get(i)?;
        match w.text.as_deref() {
            Some("command") => {
                if matches!(
                    argv.get(i + 1).and_then(|w| w.text.as_deref()),
                    Some("-v" | "-V")
                ) {
                    return None; // lookup, not a call
                }
                i = skip_opts(argv, i + 1, &[]);
            }
            Some("builtin" | "exec" | "nohup" | "time" | "doas") => {
                i = skip_opts(argv, i + 1, &["-a"])
            }
            Some("sudo") => {
                i = skip_opts(
                    argv,
                    i + 1,
                    &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U"],
                )
            }
            Some("nice") => i = skip_opts(argv, i + 1, &["-n"]),
            Some("stdbuf") => i = skip_opts(argv, i + 1, &["-i", "-o", "-e"]),
            Some("timeout") => {
                i = skip_opts(argv, i + 1, &["-s", "-k", "--signal", "--kill-after"]) + 1
            }
            Some("xargs") => {
                i = skip_opts(
                    argv,
                    i + 1,
                    &["-n", "-I", "-P", "-L", "-d", "-E", "-s", "-a"],
                )
            }
            Some("env") => {
                i += 1;
                while let Some(a) = argv.get(i).and_then(|w| w.text.as_deref()) {
                    if a == "-u" || a == "-C" || a == "-S" {
                        i += 2;
                    } else if a.starts_with('-') {
                        i += 1;
                    } else if let Some((k, v)) = a.split_once('=') {
                        env.push((k.to_string(), Some(v.to_string())));
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            _ => break,
        }
    }
    let exe = &argv[i];
    let (dynamic_exe, dashed) = match exe.text.as_deref() {
        Some(t) if is_git_exe(t) => (false, None),
        Some(t) if t.starts_with("git-") && t.len() > 4 && !t.contains('/') => {
            (false, Some(t[4..].to_string()))
        }
        Some(_) => return None,
        // $GIT, ${GIT:-git}, "$GIT_BIN": dynamic, confidence −1
        None if exe.raw.trim_matches('"').starts_with("$GIT") || exe.raw.contains("${GIT") => {
            (true, None)
        }
        None => return None,
    };
    let mut globals = Vec::new();
    let mut j = i + 1;
    if dashed.is_none() {
        // global options with arity from git(1)
        while let Some(a) = argv.get(j).and_then(|w| w.text.as_deref()) {
            let two = matches!(
                a,
                "-C" | "-c"
                    | "--git-dir"
                    | "--work-tree"
                    | "--namespace"
                    | "--config-env"
                    | "--exec-path"
                    | "--super-prefix"
            );
            let one = a.starts_with("--")
                && (a.contains('=')
                    || matches!(
                        a,
                        "--bare"
                            | "--no-pager"
                            | "--paginate"
                            | "--no-replace-objects"
                            | "--no-lazy-fetch"
                            | "--no-optional-locks"
                            | "--no-advice"
                            | "--literal-pathspecs"
                            | "--glob-pathspecs"
                            | "--noglob-pathspecs"
                            | "--icase-pathspecs"
                            | "--exec-path"
                            | "--html-path"
                            | "--man-path"
                            | "--info-path"
                    ))
                || matches!(a, "-p" | "-P");
            if two {
                let v = argv
                    .get(j + 1)
                    .and_then(|w| w.text.clone())
                    .unwrap_or_else(|| "<dyn>".into());
                globals.push(format!("{a} {v}"));
                j += 2;
            } else if one {
                globals.push(a.to_string());
                j += 1;
            } else {
                break;
            }
        }
    }
    let sub = dashed.or_else(|| argv.get(j).and_then(|w| w.text.clone()));
    let args = argv.iter().skip(j + 1).map(|w| w.text.clone()).collect();
    Some(GitCall {
        start: exe.start,
        env,
        globals,
        sub,
        args,
        dynamic_exe,
        degraded: cmd.degraded,
        nested: cmd.nested,
    })
}

// ---------------------------------------------------------------- modes

fn show(w: &Word) -> String {
    match &w.text {
        Some(t) => format!("{t:?}"),
        None => format!("<dyn {}>", w.raw.replace('\n', "⏎")),
    }
}

fn dump(path: &Path, gha: bool) {
    let bytes = std::fs::read(path).expect("read");
    let src = if gha {
        normalise_gha(&String::from_utf8_lossy(&bytes)).into_bytes()
    } else {
        bytes
    };
    let idx = LineIndex::new(&src);
    let t0 = Instant::now();
    let facts = facts_for(&src, Duration::from_secs(2));
    let dt = t0.elapsed();
    println!(
        "== {} ({} bytes, {:?}{})",
        path.display(),
        src.len(),
        dt,
        if facts.cancelled { ", CANCELLED" } else { "" }
    );
    for c in &facts.cmds {
        let (l, col) = idx.line_col(&src, c.start);
        let tag = format!(
            "{}{}",
            if c.degraded { " DEGRADED" } else { "" },
            if c.nested { " nested" } else { "" }
        );
        if let Some(g) = git_call(c) {
            let (gl, gc) = idx.line_col(&src, g.start);
            println!(
                "  {gl}:{gc} GIT sub={:?} globals={:?} env={:?} args={:?}{}{}{}",
                g.sub,
                g.globals,
                g.env,
                g.args,
                if g.dynamic_exe { " dynamic-exe" } else { "" },
                if g.degraded { " DEGRADED" } else { "" },
                if g.nested { " nested" } else { "" },
            );
        } else {
            let argv: Vec<String> = c.argv.iter().map(show).collect();
            println!("  {l}:{col} cmd {}{tag}", argv.join(" "));
        }
    }
    for r in &facts.redirects {
        let (l, c) = idx.line_col(&src, r.target.start);
        println!(
            "  {l}:{c} redirect {} {}{}",
            r.op,
            show(&r.target),
            if r.degraded { " DEGRADED" } else { "" }
        );
    }
    for t in &facts.tests {
        let (l, c) = idx.line_col(&src, t.target.start);
        println!("  {l}:{c} test {} {}", t.op, show(&t.target));
    }
    for (s, _, k) in &facts.errors {
        let (l, c) = idx.line_col(&src, *s);
        println!("  {l}:{c} {k}");
    }
    if facts.nested_regions > 0 {
        println!("  ({} nested regions re-parsed)", facts.nested_regions);
    }
}

fn is_shell_file(path: &Path, head: &[u8]) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if [".sh", ".bash"].iter().any(|e| name.ends_with(e)) {
        return true;
    }
    if !head.starts_with(b"#!") {
        return false;
    }
    let line = head.split(|&b| b == b'\n').next().unwrap_or(b"");
    let line = String::from_utf8_lossy(line);
    // Tcl's `#!/bin/sh` + `exec wish "$0"` trick: not a shell script.
    let tcl = String::from_utf8_lossy(head).contains("exec wish")
        || String::from_utf8_lossy(head).contains("exec tclsh");
    !tcl && ["/sh", "/bash", "/dash", "/ksh", "env sh", "env bash"]
        .iter()
        .any(|s| line.contains(s))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            walk(&e.path(), out);
        } else if ft.is_file() {
            out.push(e.path());
        }
    }
}

fn corpus(dirs: &[String]) {
    let mut files = Vec::new();
    for d in dirs {
        // `@list.txt`: one path per line
        if let Some(list) = d.strip_prefix('@') {
            files.extend(
                std::fs::read_to_string(list)
                    .expect("list")
                    .lines()
                    .map(PathBuf::from),
            );
        } else {
            walk(Path::new(d), &mut files);
        }
    }
    let (mut n, mut bytes, mut with_err, mut stmts, mut deg, mut git_calls, mut cancelled) =
        (0, 0, 0, 0, 0, 0, 0);
    let mut parse_time = Duration::ZERO;
    let mut git_deg = 0usize;
    let mut worst: Vec<(usize, PathBuf)> = Vec::new();
    let mut slow: Vec<(Duration, usize, usize, PathBuf)> = Vec::new();
    for f in files {
        let Ok(meta) = std::fs::metadata(&f) else {
            continue;
        };
        if meta.len() > 2 << 20 {
            continue;
        }
        // Classify from the first 512 bytes; read the rest only for shell files.
        let mut head = [0u8; 512];
        let k = {
            use std::io::Read;
            let Ok(mut fh) = std::fs::File::open(&f) else {
                continue;
            };
            fh.read(&mut head).unwrap_or(0)
        };
        if !is_shell_file(&f, &head[..k]) {
            continue;
        }
        let Ok(src) = std::fs::read(&f) else { continue };
        if !is_shell_file(&f, &src[..src.len().min(512)]) || src[..src.len().min(8192)].contains(&0)
        {
            continue;
        }
        n += 1;
        bytes += src.len();
        let t0 = Instant::now();
        let facts = facts_for(&src, Duration::from_secs(2));
        let dt = t0.elapsed();
        parse_time += dt;
        slow.push((dt, src.len(), facts.errors.len(), f.clone()));
        cancelled += usize::from(facts.cancelled);
        stmts += facts.cmds.len();
        deg += facts.cmds.iter().filter(|c| c.degraded).count();
        let g: Vec<GitCall> = facts.cmds.iter().filter_map(git_call).collect();
        git_calls += g.len();
        git_deg += g.iter().filter(|g| g.degraded).count();
        if !facts.errors.is_empty() {
            with_err += 1;
            worst.push((facts.errors.len(), f.clone()));
        }
    }
    worst.sort_by_key(|w| std::cmp::Reverse(w.0));
    println!(
        "files {n}, {:.1} MiB, {:?} total ({:.1} MiB/s)",
        bytes as f64 / 1048576.0,
        parse_time,
        bytes as f64 / 1048576.0 / parse_time.as_secs_f64()
    );
    println!(
        "files with ERROR/MISSING: {with_err} ({:.1}%)",
        100.0 * with_err as f64 / n.max(1) as f64
    );
    println!(
        "commands {stmts}, degraded {deg} ({:.2}%), cancelled {cancelled}",
        100.0 * deg as f64 / stmts.max(1) as f64
    );
    println!(
        "git calls {git_calls}, degraded {git_deg} ({:.2}%)",
        100.0 * git_deg as f64 / git_calls.max(1) as f64
    );
    for (k, p) in worst.iter().take(15) {
        println!("  {k:4} errors  {}", p.display());
    }
    slow.sort_by_key(|s| std::cmp::Reverse(s.0));
    let clean: Duration = slow.iter().filter(|s| s.2 == 0).map(|s| s.0).sum();
    let clean_bytes: usize = slow.iter().filter(|s| s.2 == 0).map(|s| s.1).sum();
    println!(
        "error-free files: {:.1} MiB/s",
        clean_bytes as f64 / 1048576.0 / clean.as_secs_f64()
    );
    println!("slowest:");
    for (d, b, e, p) in slow.iter().take(8) {
        println!("  {d:>10.1?} {b:>8} B {e:>4} err  {}", p.display());
    }
}

fn time<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let t0 = Instant::now();
    let r = f();
    println!("  {label:<46} {:>10.1?}", t0.elapsed());
    r
}

fn stress() {
    println!("stress (budget 2 s per parse):");
    let budget = Duration::from_secs(2);
    let mut big = String::new();
    while big.len() < 1 << 20 {
        big.push_str("if [ -f .git/HEAD ]; then\n  git -C \"$d\" -c core.x=y fetch origin \"refs/heads/${b}:refs/remotes/origin/$b\" | tee -a log >/dev/null\nfi\n");
    }
    let f = time("1 MiB realistic script", || {
        facts_for(big.as_bytes(), Duration::from_secs(30))
    });
    println!(
        "    -> {} cmds, {} errors, cancelled={}",
        f.cmds.len(),
        f.errors.len(),
        f.cancelled
    );

    let line = "echo x; ".repeat(1 << 17);
    let f = time("1 MiB single line", || {
        facts_for(line.as_bytes(), Duration::from_secs(30))
    });
    println!("    -> {} cmds, cancelled={}", f.cmds.len(), f.cancelled);

    let deep = format!("{}git init{}", "$(".repeat(50_000), ")".repeat(50_000));
    let f = time("50k nested $( )", || facts_for(deep.as_bytes(), budget));
    println!(
        "    -> {} cmds, {} errors, cancelled={}",
        f.cmds.len(),
        f.errors.len(),
        f.cancelled
    );

    let deep = format!("{}git init{}", "( ".repeat(50_000), " )".repeat(50_000));
    let f = time("50k nested subshells", || {
        facts_for(deep.as_bytes(), budget)
    });
    println!("    -> {} cmds, cancelled={}", f.cmds.len(), f.cancelled);

    let quotes = "\"$(\"".repeat(20_000);
    let f = time("20k unbalanced \"$(\" ", || {
        facts_for(quotes.as_bytes(), budget)
    });
    println!(
        "    -> {} errors, cancelled={}",
        f.errors.len(),
        f.cancelled
    );

    let garbage: Vec<u8> = (0..1u32 << 20)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let f = time("1 MiB random bytes", || facts_for(&garbage, budget));
    println!(
        "    -> {} errors, cancelled={}",
        f.errors.len(),
        f.cancelled
    );

    let heredocs = "cat <<EOF\n$(\nEOF\n".repeat(100_000);
    let f = time("20k broken heredocs", || {
        facts_for(heredocs.as_bytes(), budget)
    });
    println!(
        "    -> {} errors, cancelled={}",
        f.errors.len(),
        f.cancelled
    );

    // cancellation really stops work, and the parser is reusable after it
    let mut p = new_parser();
    let t0 = Instant::now();
    let r = parse(&mut p, big.as_bytes(), &[], Duration::from_millis(5));
    println!(
        "  cancel after 5 ms: returned {:?} after {:?}",
        r.map(|_| "tree"),
        t0.elapsed()
    );
    let ok = parse(&mut p, b"git init\n", &[], budget).is_some_and(|t| !t.root_node().has_error());
    println!("  parser reusable after cancel: {ok}");
}

/// Minimal quote-aware tokeniser, the shape of the planned `lex_fallback`.
fn lex_tokens(src: &[u8]) -> usize {
    let (mut n, mut i, mut in_tok) = (0usize, 0usize, false);
    let (mut sq, mut dq) = (false, false);
    while i < src.len() {
        let c = src[i];
        if sq {
            sq = c != b'\'';
        } else if dq {
            if c == b'\\' {
                i += 1;
            } else {
                dq = c != b'"';
            }
        } else {
            match c {
                b'\'' => sq = true,
                b'"' => dq = true,
                b'\\' => i += 1,
                b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' => {
                    n += usize::from(in_tok);
                    in_tok = false;
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        in_tok = true;
        i += 1;
    }
    n + usize::from(in_tok)
}

/// In-process timing, files read once: parse only / parse without callback / full facts.
fn bench(files: &[String]) {
    let srcs: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|f| (f.clone(), std::fs::read(f).expect("read")))
        .collect();
    let reps = 20;
    // Calibration: FNV-1a over 64 MiB. ~1 GiB/s on a normal modern core.
    let buf = vec![0x5au8; 64 << 20];
    let t0 = Instant::now();
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in std::hint::black_box(&buf) {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    std::hint::black_box(h);
    println!(
        "calibration: FNV-1a {:.0} MiB/s",
        64.0 / t0.elapsed().as_secs_f64()
    );
    for (name, src) in &srcs {
        // Baseline: quote-aware split on whitespace and ; & | (the planned lex_fallback).
        let t0 = Instant::now();
        for _ in 0..reps {
            std::hint::black_box(lex_tokens(std::hint::black_box(src)));
        }
        let lex = t0.elapsed() / reps;
        println!(
            "{:>8} B  lexer {lex:>9.2?} ({:>6.1} MiB/s)",
            src.len(),
            src.len() as f64 / 1048576.0 / lex.as_secs_f64()
        );
        let mut p = new_parser();
        let t0 = Instant::now();
        for _ in 0..reps {
            parse(&mut p, src, &[], Duration::from_secs(10)).unwrap();
        }
        let with_cb = t0.elapsed() / reps;
        let t0 = Instant::now();
        for _ in 0..reps {
            p.parse(src, None).unwrap();
        }
        let plain = t0.elapsed() / reps;
        let t0 = Instant::now();
        for _ in 0..reps {
            facts_for(src, Duration::from_secs(10));
        }
        let full = t0.elapsed() / reps;
        let mib = src.len() as f64 / 1048576.0;
        println!(
            "{:>8} B  parse {plain:>9.2?} ({:>5.1} MiB/s)  +callback {with_cb:>9.2?}  facts {full:>9.2?}  {name}",
            src.len(),
            mib / plain.as_secs_f64()
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("dump") => args[1..].iter().for_each(|f| dump(Path::new(f), false)),
        Some("dump-gha") => args[1..].iter().for_each(|f| dump(Path::new(f), true)),
        Some("corpus") => corpus(&args[1..]),
        Some("stress") => stress(),
        Some("bench") => bench(&args[1..]),
        Some("deep") => {
            // deep N KIND: parse-only vs facts on N-deep nesting
            let n: usize = args[1].parse().unwrap();
            let src = match args[2].as_str() {
                "cmdsub" => format!("{}git init{}", "$(".repeat(n), ")".repeat(n)),
                _ => format!("{}git init{}", "( ".repeat(n), " )".repeat(n)),
            };
            let mut p = new_parser();
            let t0 = Instant::now();
            let t = parse(&mut p, src.as_bytes(), &[], Duration::from_secs(5));
            println!(
                "parse {:?} tree={} depth-test n={n}",
                t0.elapsed(),
                t.is_some()
            );
            let t0 = Instant::now();
            let f = facts_for(src.as_bytes(), Duration::from_secs(5));
            println!(
                "facts {:?} cmds={} errors={} cancelled={}",
                t0.elapsed(),
                f.cmds.len(),
                f.errors.len(),
                f.cancelled
            );
        }
        _ => eprintln!("usage: spike-sh-ast dump|dump-gha FILE... | corpus DIR... | stress"),
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn gits(src: &str) -> Vec<GitCall> {
        facts_for(src.as_bytes(), Duration::from_secs(2))
            .cmds
            .iter()
            .filter_map(git_call)
            .collect()
    }

    fn one(src: &str) -> GitCall {
        let mut g = gits(src);
        assert_eq!(g.len(), 1, "{src:?} -> {g:?}");
        g.remove(0)
    }

    #[test]
    fn globals_then_sub() {
        let g = one("git -C repo -c core.x=y --no-pager whatchanged -p\n");
        assert_eq!(g.sub.as_deref(), Some("whatchanged"));
        assert_eq!(g.globals, ["-C repo", "-c core.x=y", "--no-pager"]);
        assert_eq!(g.args, [Some("-p".into())]);
    }

    #[test]
    fn line_continuations() {
        let src = "git \\\n  -c init.defaultObjectFormat=sha1 \\\n  init \\\n  site\n";
        let g = one(src);
        assert_eq!(g.sub.as_deref(), Some("init"));
        assert_eq!(g.globals, ["-c init.defaultObjectFormat=sha1"]);
    }

    #[test]
    fn not_calls() {
        for src in [
            "# git whatchanged\n",
            "echo \"git whatchanged\"\n",
            "echo 'git init && git fetch'\n",
            "command -v git >/dev/null\n",
            "args=(git whatchanged)\n",
            "printf '%s\\n' git init\n",
            "cat <<EOF\ngit whatchanged\nEOF\n",
        ] {
            assert!(gits(src).is_empty(), "{src:?} -> {:?}", gits(src));
        }
    }

    #[test]
    fn prefix_unwrapping() {
        let g = one("sudo -u bot env -i GIT_DIR=x nice -n 5 timeout 30 git init\n");
        assert_eq!(g.sub.as_deref(), Some("init"));
        assert_eq!(g.env, [("GIT_DIR".into(), Some("x".into()))]);
        assert_eq!(
            one("GIT_DEFAULT_HASH=sha1 git init\n").env,
            [("GIT_DEFAULT_HASH".into(), Some("sha1".into()))]
        );
        assert_eq!(
            one("\\git whatchanged\n").sub.as_deref(),
            Some("whatchanged")
        );
        assert_eq!(
            one("/usr/bin/git.exe pack-redundant\n").sub.as_deref(),
            Some("pack-redundant")
        );
        assert_eq!(
            one("git-whatchanged -p\n").sub.as_deref(),
            Some("whatchanged")
        );
        assert_eq!(
            one("find . -name x | xargs -n1 git rm\n").sub.as_deref(),
            Some("rm")
        );
        assert!(one("\"$GIT\" init\n").dynamic_exe);
        assert!(one("${GIT:-git} init\n").dynamic_exe);
    }

    #[test]
    fn control_flow_and_substitutions() {
        let src = "f() {\n  if git init \"$1\"; then\n    sha=$(git rev-parse HEAD) || exit\n  fi\n  git log | head -1\n}\ncase $x in a) git fetch ;; esac\n";
        let subs: Vec<_> = gits(src).into_iter().map(|g| g.sub.unwrap()).collect();
        assert_eq!(subs, ["init", "rev-parse", "log", "fetch"]);
    }

    #[test]
    fn nested_shell_strings_keep_file_offsets() {
        let src = "docker run img sh -c 'git init && git fetch origin'\nbash -lc \"git whatchanged\"\neval 'git pack-redundant'\n";
        let g = gits(src);
        let subs: Vec<_> = g.iter().map(|g| g.sub.clone().unwrap()).collect();
        assert_eq!(subs, ["init", "fetch", "whatchanged", "pack-redundant"]);
        assert!(g.iter().all(|g| g.nested));
        assert_eq!(&src[g[1].start..g[1].start + 9], "git fetch");
        assert_eq!(&src[g[2].start..g[2].start + 15], "git whatchanged");
    }

    #[test]
    fn heredoc_to_shell_is_a_region() {
        let src = "ssh host bash -s <<'EOF'\n  cd /srv/app\n  git whatchanged\nEOF\ncat <<EOF\ngit init\nEOF\n";
        let g = one(src);
        assert_eq!(g.sub.as_deref(), Some("whatchanged"));
        assert_eq!(&src[g.start..g.start + 15], "git whatchanged");
    }

    #[test]
    fn redirects_and_tests() {
        let src = "echo 'ref: refs/heads/main' > .git/HEAD\ncat < \"$(git rev-parse --git-dir)/HEAD\"\n[ -f .git/refs/heads/master ] && echo y\n[[ -d $GIT_DIR/branches ]]\nexec 3>>log\n";
        let f = facts_for(src.as_bytes(), Duration::from_secs(2));
        let r: Vec<_> = f
            .redirects
            .iter()
            .map(|r| (r.op.as_str(), r.target.text.clone()))
            .collect();
        assert_eq!(
            r,
            [
                (">", Some(".git/HEAD".into())),
                ("<", None),
                ("3>>", Some("log".into()))
            ]
        );
        assert!(f.redirects[1].target.raw.contains("--git-dir"));
        let t: Vec<_> = f
            .tests
            .iter()
            .map(|t| (t.op.as_str(), t.target.text.clone()))
            .collect();
        assert_eq!(
            t,
            [("-f", Some(".git/refs/heads/master".into())), ("-d", None)]
        );
        // and the substitution's git call is found too
        assert_eq!(gits(src)[0].sub.as_deref(), Some("rev-parse"));
    }

    #[test]
    fn crlf_parses_cleanly_and_spans_hold() {
        let lf = "set -e\nif [ -n \"$x\" ]; then\n  git init \\\n    site\nfi\ngit -C site fetch origin\n";
        let crlf = lf.replace('\n', "\r\n");
        let f = facts_for(crlf.as_bytes(), Duration::from_secs(2));
        assert!(f.errors.is_empty(), "CRLF errors: {:?}", f.errors);
        let g: Vec<_> = f.cmds.iter().filter_map(git_call).collect();
        assert_eq!(g.len(), 2);
        let idx = LineIndex::new(crlf.as_bytes());
        assert_eq!(idx.line_col(crlf.as_bytes(), g[1].start), (6, 1));
        assert_eq!(g[0].args, [Some("site".into())]);
    }

    #[test]
    fn lone_cr_lines() {
        let src = "a\rgit init\r";
        let idx = LineIndex::new(src.as_bytes());
        assert_eq!(idx.line_col(src.as_bytes(), 2), (2, 1));
    }

    #[test]
    fn gha_expressions() {
        let raw = "git push origin ${{ github.ref }}\ngit fetch ${{ inputs.remote }} \"${{ inputs.ref }}\"\n";
        let norm = normalise_gha(raw);
        assert_eq!(norm.len(), raw.len());
        let f = facts_for(norm.as_bytes(), Duration::from_secs(2));
        assert!(f.errors.is_empty());
        let g: Vec<_> = f.cmds.iter().filter_map(git_call).collect();
        assert_eq!(g[1].sub.as_deref(), Some("fetch"));
        // spans identical to the raw text
        assert_eq!(&raw[g[1].start..g[1].start + 9], "git fetch");
    }

    #[test]
    fn errors_keep_calls_but_degrade_them() {
        // Finding: error recovery is NOT statement-local. One bad line can wrap the
        // whole program in ERROR, so every fact in it is marked degraded.
        let src = "git init a\nif then fi ((\ngit fetch origin\n";
        let f = facts_for(src.as_bytes(), Duration::from_secs(2));
        assert!(!f.errors.is_empty());
        let g: Vec<_> = f.cmds.iter().filter_map(git_call).collect();
        let subs: Vec<_> = g.iter().map(|g| g.sub.clone().unwrap()).collect();
        assert_eq!(subs, ["init", "fetch"]);
        assert!(g.iter().all(|g| g.degraded));
    }

    #[test]
    fn yaml_block_scalar_via_included_ranges() {
        // One included range per line, indentation excluded: no SpanMap needed,
        // node offsets are file offsets. Multi-line constructs still join up.
        let yaml = "jobs:\n  b:\n    steps:\n      - run: |\n          git init site \\\n            --bare\n          if true; then\n            git -C site fetch origin\n          fi\n      - name: x\n";
        assert!(yaml.contains("site \\\n            --bare"));
        let start = yaml.find("git init").unwrap();
        let end = yaml.find("      - name").unwrap();
        let mut ranges = Vec::new();
        let mut off = start - 10; // block indent is 10
        for line in yaml[off..end].split_inclusive('\n') {
            ranges.push(range_of(
                yaml.as_bytes(),
                off + 10.min(line.len() - 1),
                off + line.len(),
            ));
            off += line.len();
        }
        let mut p = new_parser();
        let t = parse(&mut p, yaml.as_bytes(), &ranges, Duration::from_secs(2)).unwrap();
        let mut f = Facts::default();
        collect(
            &mut p,
            yaml.as_bytes(),
            &t,
            true,
            &mut f,
            Duration::from_secs(2),
        );
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        let g: Vec<_> = f.cmds.iter().filter_map(git_call).collect();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].args, [Some("site".into()), Some("--bare".into())]);
        assert_eq!(&yaml[g[1].start..g[1].start + 12], "git -C site ");
    }

    #[test]
    fn export_is_seen() {
        let f = facts_for(
            b"export GIT_DEFAULT_HASH=sha256 GIT_DIR\n",
            Duration::from_secs(2),
        );
        assert_eq!(f.cmds[0].argv[0].text.as_deref(), Some("export"));
        assert!(f.cmds[0].argv[1].raw.starts_with("GIT_DEFAULT_HASH="));
    }
}
