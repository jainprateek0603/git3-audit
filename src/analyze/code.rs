//! Source code → the same facts as shell (arch §6.3): list-form argv
//! (`["git", "whatchanged"]`, `Command::new("git").arg("init")`), command
//! strings given to an exec-like call (`os.system("git …")`, backticks), and
//! file APIs on git-dir paths (`open(".git/HEAD")`, `Path(".git") / "refs"`).
//!
//! The string/bracket tokenizer (`code_lex`) is not a parser. A path or
//! command string only becomes a fact when the code around it uses it as one,
//! so log messages and docs stay silent.

use super::access::{self, AccessMode, AccessVia, FileAccess};
use super::code_lex::{Lit, Tok, close_brace, tokenize};
use super::git::{self, Via};
use super::paths::{PathExpr, git_rel};
use super::{CommandCall, Facts, Span, Word, cap, sh};
use crate::classify::CodeLang;

/// Enclosing calls inspected around one path.
const MAX_CLIMB: usize = 12;

impl Lit {
    fn word(&self) -> Word {
        Word {
            text: (!self.dynamic).then(|| self.text.clone()),
            raw: cap(&self.text, 256),
            span: self.inner.clone(),
        }
    }
}

pub(super) fn facts(lang: CodeLang, src: &str) -> Facts {
    let mut facts = Facts::default();
    if matches!(lang, CodeLang::Sql | CodeLang::Prisma) {
        return facts;
    }
    let toks = tokenize(lang, src);
    let code = Code::new(lang, src, &toks);
    let mut calls: Vec<(CommandCall, Via)> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t {
            Tok::Punct(b'(' | b'[' | b'{', _) => {
                calls.extend(code.argv(i).map(|c| (c, Via::ListForm)));
            }
            Tok::Str(l) if l.text.contains("git") && code.is_script(i) => {
                code.script(l, &mut calls, &mut facts.accesses);
            }
            Tok::Str(l) if l.text.contains(".git") => facts.accesses.extend(code.path_access(i)),
            _ => {}
        }
    }
    calls.sort_by_key(|(c, _)| c.span.start);
    for (c, via) in calls {
        let git = git::git_call(&c, facts.commands.len());
        let acc = access::from_command(&c);
        if git.is_none() && acc.is_empty() {
            continue;
        }
        if let Some(mut g) = git {
            if g.via == Via::Shell {
                g.via = via;
            }
            facts.git_calls.push(g);
        }
        facts.accesses.extend(acc);
        facts.commands.push(c);
    }
    facts.accesses.sort_by_key(|a| a.span.start);
    facts
}

/// Calls whose first argument is a shell command line.
const EXEC: &[&str] = &[
    "system",
    "popen",
    "Popen",
    "run",
    "call",
    "check_call",
    "check_output",
    "getoutput",
    "getstatusoutput",
    "exec",
    "execSync",
    "execAsync",
    "execCommand",
    "execaCommand",
    "execaCommandSync",
    "spawn",
    "spawnSync",
    "shell_exec",
    "passthru",
    "proc_open",
    "capture2",
    "capture2e",
    "capture3",
    "sh",
    "bat",
    "shell",
];

const SHELLS: &[&str] = &["sh", "bash", "dash", "zsh", "/bin/sh", "/bin/bash"];

/// Calls that build a path and return it.
const PATH_CTORS: &[&str] = &[
    "join",
    "Join",
    "joinpath",
    "resolve",
    "Path",
    "PurePath",
    "PosixPath",
    "Pathname",
    "PathBuf",
    "File",
    "Combine",
    "expand_path",
    "abspath",
    "realpath",
    "normalize",
    "catfile",
    "catdir",
];

/// Calls and keywords that pass a value through.
const TRANSPARENT: &[&str] = &["str", "String", "fspath", "await", "return", "in", "if"];

struct Code<'a> {
    lang: CodeLang,
    src: &'a str,
    toks: &'a [Tok],
    /// Matching bracket of each bracket token.
    pair: Vec<Option<usize>>,
    /// Innermost enclosing opening bracket of each token.
    parent: Vec<Option<usize>>,
}

impl<'a> Code<'a> {
    fn new(lang: CodeLang, src: &'a str, toks: &'a [Tok]) -> Self {
        let mut pair = vec![None; toks.len()];
        let mut parent = vec![None; toks.len()];
        let mut open: Vec<usize> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            if let Tok::Punct(b')' | b']' | b'}', _) = t
                && let Some(o) = open.pop()
            {
                pair[o] = Some(i);
                pair[i] = Some(o);
            }
            parent[i] = open.last().copied();
            if let Tok::Punct(b'(' | b'[' | b'{', _) = t {
                open.push(i);
            }
        }
        Code {
            lang,
            src,
            toks,
            pair,
            parent,
        }
    }

    fn ident(&self, i: usize) -> Option<&'a str> {
        match self.toks.get(i)? {
            Tok::Ident(s) => Some(&self.src[s.clone()]),
            _ => None,
        }
    }

    fn lit(&self, i: usize) -> Option<&'a Lit> {
        match self.toks.get(i)? {
            Tok::Str(l) => Some(l),
            _ => None,
        }
    }

    fn is(&self, i: usize, c: u8) -> bool {
        matches!(self.toks.get(i), Some(Tok::Punct(p, _)) if *p == c)
    }

    fn span(&self, i: usize) -> Span {
        match &self.toks[i] {
            Tok::Str(l) => l.span.clone(),
            Tok::Regex(s) | Tok::Ident(s) => s.clone(),
            Tok::Punct(_, at) => *at..*at + 1,
        }
    }

    /// Name of the function whose argument list opens at `open`.
    fn callee(&self, open: usize) -> Option<&'a str> {
        if !self.is(open, b'(') {
            return None;
        }
        let k = open.checked_sub(1)?;
        // Ruby predicates and Rust macros: `exist?(`, `vec!(`
        let k = if self.is(k, b'?') || self.is(k, b'!') {
            k.checked_sub(1)?
        } else {
            k
        };
        self.ident(k)
    }

    fn is_ctor(&self, open: usize) -> bool {
        self.callee(open).is_some_and(|c| {
            PATH_CTORS.contains(&c)
                // Paths.get(…), Path.of(…)
                || (matches!(c, "get" | "of")
                    && open >= 3
                    && matches!(self.ident(open - 3), Some("Paths" | "Path")))
        })
    }

    /// Token ranges of the comma-separated elements of a bracket group.
    fn elements(&self, open: usize) -> Vec<Span> {
        let Some(close) = self.pair[open] else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut start = open + 1;
        let mut i = start;
        while i < close {
            if self.is(i, b',') {
                out.push(start..i);
                start = i + 1;
            } else if let Tok::Punct(b'(' | b'[' | b'{', _) = self.toks[i]
                && let Some(c) = self.pair[i]
            {
                i = c;
            }
            i += 1;
        }
        if start < close {
            out.push(start..close);
        }
        out
    }

    /// `["a", "b"]`, `&["a"]`, `vec!["a"]`, `[]string{"a"}` → its bracket.
    fn as_list(&self, el: &Span) -> Option<usize> {
        let last = el.end.checked_sub(1)?;
        let open = self.pair[last].filter(|o| el.contains(o))?;
        if self.is(open, b'(') {
            return None;
        }
        let plain = (el.start..open).all(|i| {
            b"&![]".iter().any(|c| self.is(i, *c))
                || matches!(self.ident(i), Some("vec" | "string" | "new" | "String"))
        });
        // `{ cwd: x }` is an options object, not an argument list
        (plain && (self.is(open, b'[') || open > el.start)).then_some(open)
    }

    fn element_word(&self, el: &Span) -> Option<Word> {
        if el.is_empty() {
            return None;
        }
        if el.len() == 1
            && let Some(l) = self.lit(el.start)
        {
            return Some(l.word());
        }
        let span = self.span(el.start).start..self.span(el.end - 1).end;
        Some(Word {
            text: None,
            raw: cap(&self.src[span.clone()], 256),
            span,
        })
    }

    fn list_words(&self, open: usize) -> Vec<Word> {
        self.elements(open)
            .iter()
            .filter_map(|e| self.element_word(e))
            .collect()
    }

    /// List-form command in the bracket group at `open`.
    fn argv(&self, open: usize) -> Option<CommandCall> {
        self.pair[open]?;
        let list = !self.is(open, b'(');
        // a command list starts with a string literal (cheap reject)
        let first = self.lit(open + 1)?;
        let exe = first.text.rsplit(['/', '\\']).next().unwrap_or("");
        if !list && exe != "git" && exe != "git.exe" && !exe.starts_with("git-") {
            return None;
        }
        let elements = self.elements(open);
        let mut argv = Vec::new();
        for (k, el) in elements.iter().enumerate() {
            if !list
                && k > 0
                && let Some(inner) = self.as_list(el)
            {
                // execFile('git', ['init'], { cwd })
                argv.extend(self.list_words(inner));
                break;
            }
            argv.extend(self.element_word(el));
        }
        if self.lang == CodeLang::Rust && !list && elements.len() == 1 {
            self.builder_args(open, &mut argv);
        }
        // one string in brackets is a lookup, not a command: `x["git"]`
        if argv.len() < 2 {
            return None;
        }
        let end = argv.last().map_or(first.inner.end, |w| w.span.end);
        Some(CommandCall {
            env: Vec::new(),
            argv,
            span: first.inner.start..end,
            degraded: false,
            nested: false,
            scopes: Vec::new(),
            declaration: false,
        })
    }

    /// `Command::new("git").arg("x").args(["y"])`: words after the program.
    fn builder_args(&self, open: usize, argv: &mut Vec<Word>) {
        if self.callee(open) != Some("new") {
            return;
        }
        let mut close = self.pair[open];
        while let Some(c) = close
            && self.is(c + 1, b'.')
            && self.is(c + 3, b'(')
        {
            let o = c + 3;
            let el = self.elements(o).into_iter().next();
            if let Some(el) = el {
                match (self.ident(c + 2), self.as_list(&el)) {
                    (Some("args"), Some(inner)) => argv.extend(self.list_words(inner)),
                    (Some("arg" | "args"), _) => argv.extend(self.element_word(&el)),
                    _ => {}
                }
            }
            close = self.pair[o];
        }
    }

    /// Literal `i` is run by a shell.
    fn is_script(&self, i: usize) -> bool {
        use CodeLang::*;
        let Some(l) = self.lit(i) else { return false };
        // `spawn("git", […])` names a program, not a command line
        if !l.text.trim().contains(char::is_whitespace) {
            return false;
        }
        if l.backtick && matches!(self.lang, Ruby | Perl | Php) {
            return true;
        }
        let Some(prev) = i.checked_sub(1) else {
            return false;
        };
        if let Some(name) = self.ident(prev) {
            // sh "git …", system 'git …', zx $`git …`
            return (matches!(self.lang, Groovy | Ruby | Perl) && EXEC.contains(&name))
                || (l.backtick && self.lang == JavaScript && name == "$");
        }
        // sh(script: "git …")
        if self.lang == Groovy && self.is(prev, b':') && i >= 2 {
            return self.ident(i - 2) == Some("script");
        }
        let Some(open) = self.parent[i] else {
            return false;
        };
        if prev == open {
            return self.callee(open).is_some_and(|c| EXEC.contains(&c));
        }
        // ["bash", "-c", "git …"]
        i == open + 5
            && self
                .lit(open + 1)
                .is_some_and(|s| SHELLS.contains(&s.text.as_str()))
            && self
                .lit(open + 3)
                .is_some_and(|f| f.text.starts_with('-') && f.text.ends_with('c'))
    }

    /// Facts of a command string, with spans moved into the file.
    fn script(&self, l: &Lit, calls: &mut Vec<(CommandCall, Via)>, accesses: &mut Vec<FileAccess>) {
        let (cmds, redirects, tests, _) = sh::commands(&blank_interpolations(&l.text));
        let place = |s: &mut Span| {
            *s = if l.verbatim {
                l.inner.start + s.start..l.inner.start + s.end
            } else {
                l.inner.clone() // escapes shift offsets: the whole string
            }
        };
        for mut c in cmds {
            place(&mut c.span);
            for w in c.argv.iter_mut().chain(c.env.iter_mut().map(|(_, w)| w)) {
                place(&mut w.span);
            }
            calls.push((c, Via::StringCmd));
        }
        let more = redirects
            .into_iter()
            .filter_map(access::from_redirect)
            .chain(tests.into_iter().filter_map(access::from_test));
        accesses.extend(more.map(|mut a| {
            place(&mut a.span);
            a
        }));
    }

    /// Git-dir path that starts at literal `i`, and how it is used.
    fn path_access(&self, i: usize) -> Option<FileAccess> {
        let first = self.lit(i)?;
        let (raw, last) = if git_rel(&first.text)?.is_empty() {
            self.joined_path(i)?
        } else {
            (first.text.clone(), i)
        };
        let joined = last != i;
        let (mut mode, is_path) = self.usage(i);
        if joined && mode.is_none() {
            mode = self.usage(last).0; // x.join(".git").join("HEAD").exists()
        }
        if mode.is_none() && !is_path && !joined {
            return None; // just a string
        }
        let rel = git_rel(&raw).filter(|r| !r.is_empty())?;
        Some(FileAccess {
            span: if joined {
                first.inner.start..self.span(last).end
            } else {
                first.inner.clone()
            },
            path: PathExpr {
                dynamic: rel.contains('$') || first.dynamic,
                raw,
                git_rel: Some(rel),
            },
            mode: mode.unwrap_or(AccessMode::Unknown),
            via: AccessVia::Api,
            degraded: joined || mode.is_none(),
        })
    }

    /// Path built from literal `i` (`….git`) and the pieces after it, and its
    /// last token: `join(r, ".git", "HEAD")`, `Path(".git") / "refs" / b`,
    /// `x.join(".git").join("HEAD")`.
    fn joined_path(&self, i: usize) -> Option<(String, usize)> {
        let mut raw = self.lit(i)?.text.clone();
        let mut last = i;
        let commas = self.parent[i].is_some_and(|o| self.is_ctor(o));
        loop {
            let mut n = last + 1;
            if self.is(n, b')') && self.pair[n].is_some_and(|o| self.is_ctor(o)) {
                n += 1;
                if self.is(n, b'.')
                    && matches!(self.ident(n + 1), Some("join" | "joinpath" | "resolve"))
                    && self.is(n + 2, b'(')
                {
                    n += 3;
                } else if self.is(n, b'/') {
                    n += 1;
                } else {
                    break;
                }
            } else if self.is(n, b'/') || (commas && self.is(n, b',')) {
                n += 1;
            } else {
                break;
            }
            match self.toks.get(n) {
                Some(Tok::Str(l)) => {
                    raw.push('/');
                    raw.push_str(&l.text);
                    last = n;
                }
                Some(Tok::Ident(_)) => {
                    raw.push_str("/$x");
                    last = n;
                    break;
                }
                _ => break,
            }
        }
        (last != i).then_some((raw, last))
    }

    /// What the code does with the path at token `at`, and whether a path
    /// constructor was seen on the way out.
    fn usage(&self, mut at: usize) -> (Option<AccessMode>, bool) {
        // File.read ".git/HEAD"
        if matches!(self.lang, CodeLang::Ruby | CodeLang::Perl) && at > 0 {
            let k = if self.is(at - 1, b'?') { 2 } else { 1 };
            let name = at.checked_sub(k).and_then(|k| self.ident(k));
            if let Some(m) = name.and_then(|n| api(n, false)) {
                return (Some(m), true);
            }
        }
        let mut is_path = false;
        for _ in 0..MAX_CLIMB {
            let Some(open) = self.parent[at].filter(|o| self.is(*o, b'(')) else {
                break;
            };
            let Some(close) = self.pair[open] else { break };
            let ctor = self.is_ctor(open);
            let callee = self.callee(open).filter(|c| !TRANSPARENT.contains(c));
            if let Some(name) = callee
                && !ctor
            {
                let els = self.elements(open);
                let arg = els.iter().position(|e| e.contains(&at)).unwrap_or(0);
                // `f.write("…")` writes text; `fs::write(path, data)` a file
                let mode = match api(name, els.len() > 1 && arg == 0) {
                    Some(AccessMode::Read) if matches!(name, "open" | "fopen" | "Open") => {
                        Some(self.open_mode(&els, 1))
                    }
                    Some(AccessMode::Move) if arg == 1 => Some(AccessMode::Write),
                    m => m,
                };
                return (mode, is_path);
            }
            is_path |= ctor;
            // Path(".git/HEAD").read_text(), root.join(".git/HEAD").exists()
            if self.is(close + 1, b'.')
                && let Some(m) = self.ident(close + 2)
                && let Some(mode) = method(m)
            {
                let mode = if m == "open" && self.is(close + 3, b'(') {
                    self.open_mode(&self.elements(close + 3), 0)
                } else {
                    mode
                };
                return (Some(mode), true);
            }
            at = open;
        }
        (None, is_path)
    }

    /// Mode of `open(path, "w")` from its mode argument.
    fn open_mode(&self, els: &[Span], from: usize) -> AccessMode {
        let flags = els.iter().skip(from).find_map(|e| {
            let l = self.lit(e.end.checked_sub(1)?)?;
            let named = e.len() == 3 && self.ident(e.start) == Some("mode");
            (l.text.len() <= 3 && (e.len() == 1 || named)).then_some(l.text.as_str())
        });
        match flags {
            Some(f) if f.contains('a') => AccessMode::Append,
            Some(f) if f.contains(['w', 'x', '+', '>']) => AccessMode::Write,
            _ => AccessMode::Read,
        }
    }
}

/// File API by function name. `first_of_many`: the path is the first of
/// several arguments.
fn api(name: &str, first_of_many: bool) -> Option<AccessMode> {
    use AccessMode::*;
    Some(match name {
        "open" | "Open" | "fopen" | "read" | "readFile" | "readFileSync" | "ReadFile"
        | "read_to_string" | "file_get_contents" | "ReadAllText" | "ReadAllLines"
        | "ReadAllBytes" | "readAllLines" | "readString" | "readAllBytes" | "readlines"
        | "createReadStream" | "FileReader" | "FileInputStream" | "OpenText" | "OpenRead"
        | "readlink" => Read,
        "write" if first_of_many => Write,
        "writeFile" | "writeFileSync" | "WriteFile" | "WriteAllText" | "WriteAllLines"
        | "file_put_contents" | "Create" | "createWriteStream" | "FileWriter"
        | "FileOutputStream" | "writeString" | "outputFile" | "outputFileSync" | "mkdir"
        | "makedirs" | "mkdirSync" | "mkdir_p" | "Mkdir" | "MkdirAll" | "create_dir_all"
        | "touch" => Write,
        "appendFile" | "appendFileSync" | "AppendAllText" => Append,
        "remove" | "unlink" | "unlinkSync" | "Remove" | "RemoveAll" | "rmSync" | "rmtree"
        | "remove_file" | "remove_dir_all" | "rm_f" | "rm_rf" | "rimraf" | "Delete" => Delete,
        "rename" | "renameSync" | "Rename" | "move" | "Move" | "mv" => Move,
        "exists" | "existsSync" | "exist" | "isfile" | "isdir" | "file_exists" | "is_file"
        | "is_dir" | "lexists" | "Exists" | "stat" | "Stat" | "Lstat" | "lstat" | "statSync"
        | "access" | "accessSync" | "getmtime" | "pathExists" | "pathExistsSync" => Exists,
        "listdir" | "scandir" | "readdir" | "readdirSync" | "ReadDir" | "read_dir" | "walk"
        | "Walk" | "WalkDir" | "glob" | "Glob" | "globSync" | "GetFiles" => List,
        _ => return None,
    })
}

/// File API as a method on a path value.
fn method(name: &str) -> Option<AccessMode> {
    use AccessMode::*;
    Some(match name {
        "read_text" | "read_bytes" | "readText" | "readLines" | "read" | "open" => Read,
        "write_text" | "write_bytes" | "writeText" | "mkdir" | "mkdirs" | "touch"
        | "createNewFile" => Write,
        "unlink" | "rmdir" | "delete" => Delete,
        "rename" | "renameTo" => Move,
        "exists" | "is_file" | "is_dir" | "isFile" | "isDirectory" | "try_exists" | "stat"
        | "metadata" | "exist" => Exists,
        "iterdir" | "glob" | "rglob" | "read_dir" | "listFiles" | "walk" => List,
        _ => return None,
    })
}

/// `${x}`, `#{x}`, `{x}` → same-length `_`, so a shell reads one word.
/// `$x` stays: it is an expansion in shell too.
fn blank_interpolations(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        let next = b.get(i + 1).copied().unwrap_or(0);
        let open = match b[i] {
            b'$' | b'#' if next == b'{' => i + 1,
            // f"{x}", not a shell group `{ …; }`
            b'{' if next.is_ascii_alphabetic() || next == b'_' => i,
            _ => {
                i += 1;
                continue;
            }
        };
        let Some(end) = close_brace(b, open) else {
            break;
        };
        out[i..end].fill(b'_');
        i = end;
    }
    // Whole characters were replaced, so this is UTF-8.
    String::from_utf8(out).unwrap_or_else(|_| t.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use CodeLang::*;

    fn git(lang: CodeLang, t: &str) -> Vec<String> {
        facts(lang, t)
            .git_calls
            .iter()
            .map(|g| {
                let mut v = vec![g.sub.as_ref().map_or("-", Word::display)];
                v.extend(g.args.iter().map(Word::display));
                v.join(" ")
            })
            .collect()
    }

    fn acc(lang: CodeLang, t: &str) -> Vec<(AccessMode, String, bool)> {
        facts(lang, t)
            .accesses
            .into_iter()
            .map(|a| (a.mode, a.path.git_rel.unwrap_or_default(), a.degraded))
            .collect()
    }

    #[test]
    fn list_form_calls() {
        for (l, t) in [
            (Python, "subprocess.run(['git', 'log', '-1'], check=True)"),
            (Python, "run([\"/usr/bin/git\", \"log\", \"-1\",])"),
            (JavaScript, "execFile('git', ['log', '-1'], { cwd: d })"),
            (JavaScript, "spawnSync(\"git\", [\"log\", \"-1\"])"),
            (Go, "exec.Command(\"git\", \"log\", \"-1\")"),
            (Go, "[]string{\"git\", \"log\", \"-1\"}"),
            (Jvm, "new ProcessBuilder(\"git\", \"log\", \"-1\")"),
            (Jvm, "new String[]{\"git\", \"log\", \"-1\"}"),
            (
                Rust,
                "Command::new(\"git\").arg(\"log\").arg(\"-1\").output()?",
            ),
            (
                Rust,
                "Command::new(\"git\").current_dir(&d).args([\"log\", \"-1\"])",
            ),
            (Rust, "Command::new(\"git\").args(&[\"log\", \"-1\"])"),
        ] {
            assert_eq!(git(l, t), ["log -1"], "{t}");
        }
        assert_eq!(
            git(Python, "run(['git', '-C', d, 'log'])"),
            ["log"],
            "globals are parsed"
        );
        for t in [
            "x = d['git']; y = ('a', 'git')",
            "# run(['git', 'log'])",
            "['apt-get', 'install', 'git']",
        ] {
            assert!(git(Python, t).is_empty(), "{t}");
        }
    }

    #[test]
    fn command_strings() {
        for (l, t) in [
            (Python, "os.system('git log -1')"),
            (
                Python,
                "subprocess.check_output(\"git log -1\", shell=True)",
            ),
            (Python, "run(['bash', '-c', 'git log -1'])"),
            (JavaScript, "execSync(`git log -1`)"),
            (JavaScript, "await $`git log -1`"),
            (Ruby, "x = `git log -1`"),
            (Ruby, "system \"git log -1\""),
            (Php, "shell_exec('git log -1');"),
            (Groovy, "sh 'git log -1'"),
            (Groovy, "sh(script: \"git log -1\", returnStdout: true)"),
            (Groovy, "sh '''\n  git log -1\n'''"),
        ] {
            assert_eq!(git(l, t), ["log -1"], "{t}");
        }
        for (l, t) in [
            (Python, "print('git log -1')"),
            (Python, "raise X('run git log -1')"),
            (JavaScript, "const s = `git log -1`"),
            (Go, "x := `git log -1`"),
        ] {
            assert!(git(l, t).is_empty(), "{t}");
        }
        assert_eq!(git(Ruby, "`git log #{a + b} -1`"), ["log ________ -1"]);
    }

    #[test]
    fn spans_point_into_the_file() {
        let t = "é = 1\nos.system('cd x && git log')\nrun(['git', 'gc'])\n";
        let f = facts(Python, t);
        let s: Vec<_> = f.git_calls.iter().map(|g| &t[g.span.clone()]).collect();
        assert_eq!(s, ["git log", "git', 'gc"]);
        let t = "os.system(\"echo \\\"é\\\"; git log\")";
        assert_eq!(
            &t[facts(Python, t).git_calls[0].span.clone()],
            "echo \\\"é\\\"; git log",
            "escapes: whole literal"
        );
        let t = "p = os.path.join(r, '.git', 'HEAD')";
        assert_eq!(
            &t[facts(Python, t).accesses[0].span.clone()],
            ".git', 'HEAD'"
        );
    }

    #[test]
    fn file_apis() {
        use AccessMode::*;
        for (l, t, m, p, degraded) in [
            (Python, "open('.git/HEAD').read()", Read, "HEAD", false),
            (Python, "open('.git/HEAD', 'w')", Write, "HEAD", false),
            (Python, "open('.git/HEAD', mode='a')", Append, "HEAD", false),
            (Python, "open(f'{r}/.git/HEAD')", Read, "HEAD", false),
            (Python, "open(d + '/.git/HEAD')", Read, "HEAD", false),
            (Python, "os.path.exists('.git/HEAD')", Exists, "HEAD", false),
            (
                Python,
                "if ('.git/HEAD').exists(): x",
                Exists,
                "HEAD",
                false,
            ),
            (Python, "Path('.git/HEAD').read_text()", Read, "HEAD", false),
            (
                Python,
                "open(join(r, '.git', 'refs', b))",
                Read,
                "refs/$x",
                true,
            ),
            (
                Python,
                "p = join(r, '.git', 'packed-refs')",
                Unknown,
                "packed-refs",
                true,
            ),
            (Python, "p = Path('.git') / 'refs'", Unknown, "refs", true),
            (
                Python,
                "(root / '.git' / 'HEAD').read_text()",
                Read,
                "HEAD",
                true,
            ),
            (
                JavaScript,
                "fs.readFileSync(path.join(d, '.git', 'HEAD'), 'utf8')",
                Read,
                "HEAD",
                true,
            ),
            (
                JavaScript,
                "fs.existsSync(`${d}/.git/HEAD`)",
                Exists,
                "HEAD",
                false,
            ),
            (Go, "os.ReadFile(\".git/HEAD\")", Read, "HEAD", false),
            (
                Go,
                "os.Stat(filepath.Join(d, \".git\", \"HEAD\"))",
                Exists,
                "HEAD",
                true,
            ),
            (
                Rust,
                "fs::read_to_string(root.join(\".git/HEAD\"))?",
                Read,
                "HEAD",
                false,
            ),
            (Rust, "fs::write(\".git/HEAD\", x)", Write, "HEAD", false),
            (
                Rust,
                "r.join(\".git\").join(\"HEAD\").exists()",
                Exists,
                "HEAD",
                true,
            ),
            (Ruby, "File.read('.git/HEAD')", Read, "HEAD", false),
            (Ruby, "File.exist?('.git/HEAD')", Exists, "HEAD", false),
            (Ruby, "File.read '.git/HEAD'", Read, "HEAD", false),
            (Python, "run(['cat', '.git/HEAD'])", Read, "HEAD", false),
        ] {
            assert_eq!(acc(l, t), [(m, p.to_string(), degraded)], "{t}");
        }
        for t in [
            "print('.git/HEAD')",
            "x = '.git/HEAD'",
            "f.write('.git/HEAD')",
            "IGNORE = ['.git', 'refs']",
            "os.path.join(r, '.github', 'HEAD')",
            "os.path.join(r, '.git')",
        ] {
            assert!(acc(Python, t).is_empty(), "{t}");
        }
    }

    #[test]
    fn hostile_inputs_finish() {
        for t in [
            "(".repeat(200_000),
            "open(('.git/HEAD'".repeat(20_000),
            "[['git',".repeat(50_000),
            "'\"`".repeat(50_000),
            "r#\"".repeat(5_000),
            "[/".repeat(50_000),
        ] {
            for l in [Python, JavaScript, Ruby, Rust, Php] {
                let _ = facts(l, &t);
            }
        }
        for t in [
            "'", "\"\\", "r#", "$\"{", "@\"", "`${", "/", "'é", "b'", "f'{é",
        ] {
            for l in [
                Python, JavaScript, Ruby, Rust, Php, CSharp, Go, Jvm, C, Groovy,
            ] {
                let _ = facts(l, t);
            }
        }
    }
}
