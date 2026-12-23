//! G3204 to G3207: code that builds the size of a SHA-1 object ID in
//! without writing a pattern. Git 3.0 creates SHA-256 repositories, whose
//! object IDs have 64 hex digits (32 bytes).
//!
//! A `40` alone says nothing, so each rule also needs a name or a command
//! that stands for an object ID ([`names`]). Off by default until their
//! precision is measured on more code (plan §5, M5).

use std::ops::Range;

use super::{
    ALL_GIT, At, Confidence, DefaultState, Example, FileCtx, FixTemplate, Hit, Premise,
    PremiseStatus, Rule, RuleMeta, Severity, Sink, UnitCtx, change, g32xx,
};
use crate::analyze::{Facts, pwsh_text};
use crate::classify::{CodeLang, FileKind};
use crate::extract::Lang;
use crate::version::GitVersion;

mod code;
mod names;
mod shell;

use code::Code;

/// A match in one text.
struct Found {
    /// The code, for the message.
    text: String,
    /// The name fits other digests too.
    weak: bool,
    range: Range<usize>,
}

impl Found {
    /// Mark a width in bytes (20), not in digits.
    fn binary(&mut self, yes: bool) {
        if yes {
            self.text.push('\u{0}');
        }
    }

    fn is_binary(&self) -> bool {
        self.text.ends_with('\u{0}')
    }
}

/// Does `test` hold for the text up to `lines` lines around `span`?
fn near(src: &str, span: Range<usize>, lines: usize, test: impl Fn(&str) -> bool) -> bool {
    test(&src[code::around(src, span, lines)])
}

type InCode = fn(&Code<'_>, &mut Vec<Found>);
type InShell = fn(&str, &Facts, &mut Vec<Found>);

pub(super) struct WidthRule {
    meta: RuleMeta,
    /// Skip a text without any of these (ASCII case-insensitive).
    needles: &'static [&'static str],
    code: InCode,
    shell: Option<InShell>,
    /// Also read other files line by line as SQL (G3205).
    sql_lines: bool,
    /// `{}` is the code that was found.
    message: fn(&str) -> String,
}

impl WidthRule {
    fn wanted(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        self.needles.iter().any(|n| lower.contains(n))
    }

    fn report(
        &self,
        file: &FileCtx<'_>,
        found: Vec<Found>,
        sink: &mut Sink,
        at: impl Fn(Range<usize>) -> At,
    ) {
        if found.is_empty() {
            return;
        }
        let git = names::mentions_git(file.rel, &file.source.text);
        for f in found {
            let minus = u8::from(f.weak && (!git || f.is_binary()));
            sink.push(Hit {
                code: self.meta.code,
                at: at(f.range),
                message: (self.message)(&f.text),
                minus,
                fix: None,
                related: Vec::new(),
                severity: None,
            });
        }
    }
}

impl Rule for WidthRule {
    fn meta(&self) -> &RuleMeta {
        &self.meta
    }

    fn anchors(&self) -> &'static [&'static str] {
        self.needles
    }

    /// SQL in scripts, recipes, Dockerfiles and YAML.
    fn check_file(&self, file: &FileCtx<'_>, sink: &mut Sink) {
        let text = &file.source.text;
        if !self.sql_lines
            || matches!(
                file.kind,
                FileKind::Code(_) | FileKind::Docs | FileKind::GitConfig
            )
            || !self.wanted(text)
        {
            return;
        }
        let lines = match file.kind {
            FileKind::Pwsh => pwsh_text(text).map(|t| g32xx::without(text, &t.comments)),
            _ => None,
        };
        for line in lines.unwrap_or_else(|| g32xx::uncommented(text, false)) {
            let mut found = Vec::new();
            (self.code)(&Code::new(CodeLang::Sql, &text[line.clone()]), &mut found);
            self.report(file, found, sink, |r| {
                At::File(line.start + r.start..line.start + r.end)
            });
        }
    }

    fn check_unit(&self, file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink) {
        let regions = unit.unit.regions.iter().zip(&unit.facts.regions);
        for (region, (r, facts)) in regions.enumerate() {
            if !self.wanted(&r.text) {
                continue;
            }
            let mut found = Vec::new();
            match r.lang {
                Lang::Code(l) => (self.code)(&Code::new(l, &r.text), &mut found),
                Lang::Pwsh if !self.sql_lines => {
                    (self.code)(&Code::pwsh(&no_comments(&r.text)), &mut found);
                }
                Lang::Sh => {
                    if let Some(check) = self.shell {
                        check(&r.text, facts, &mut found);
                    }
                }
                _ => {}
            }
            self.report(file, found, sink, |span| At::Region { region, span });
        }
    }
}

/// PowerShell text with its comments blanked out, at the same length.
fn no_comments(text: &str) -> String {
    let mut b = text.as_bytes().to_vec();
    for c in pwsh_text(text).map(|t| t.comments).unwrap_or_default() {
        for x in b[c].iter_mut().filter(|x| **x != b'\n') {
            *x = b' ';
        }
    }
    String::from_utf8(b).unwrap_or_else(|_| text.to_string())
}

const fn fix(id: &'static str, text: &'static str) -> FixTemplate {
    FixTemplate {
        id,
        text,
        replacement: None,
        min_git: ALL_GIT,
    }
}

pub(super) static G3204: WidthRule = WidthRule {
    meta: RuleMeta {
        code: "G3204",
        slug: "oid-length-literal-check",
        title: "object ID length compared with 40",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::Medium,
        default: DefaultState::Off,
        change: change::SHA256,
        explain: "SHA-256 object IDs have 64 hex digits, so a test for a length of 40 rejects them, or takes a full ID for something else.\n\n\
                  The rule needs a name that stands for one object ID (`sha`, `commit_id`, `oid`, `headSha`). `hash`, `sha1` and `rev` also name other things, so the confidence is low in a file that never mentions Git. It stays silent when 64 or SHA-256 appears within 3 lines, and for `<` and `>=`, which treat a longer ID as full.",
        fixes: &[
            fix(
                "accept-both",
                "accept both lengths: 40 (SHA-1) and 64 (SHA-256)",
            ),
            FixTemplate {
                id: "ask-git",
                text: "compare with the format of the repository: `git rev-parse --show-object-format` prints `sha1` or `sha256`",
                replacement: None,
                min_git: GitVersion::new(2, 25, 0),
            },
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.py", "if len(commit_sha) == 40:\n    pin(commit_sha)\n"),
            Example::fires("a.js", "const full = headSha.length === 40;\n"),
            Example::fires("test_a.py", "self.assertEqual(len(head.hexsha), 40)\n"),
            Example::fires("a.sh", "[ ${#sha} -eq 40 ] || exit 1\n"),
            Example::fires(
                "a.go",
                "if len(opts.Commit) != 40 {\n\treturn errShort\n}\n",
            ),
            Example::fires("a.rs", "let ok = 40 == oid.len();\n"),
            Example::fires("a.c", "if (strlen(oid) == 40) use(oid);\n"),
            Example::fires(
                "a.ps1",
                "if ($sha.Length -ne 40) { throw 'git: not an ID' }\n",
            ),
            Example::fires("Makefile", "check:\n\t@sha=$(REV); [ $${#sha} -eq 40 ]\n"),
            Example::silent(
                "a.py",
                "if len(commit_sha) in (40, 64):\n    pin(commit_sha)\n",
            ),
            Example::silent("a.py", "ok = len(sha) == 40 or len(sha) == 64\n"),
            Example::silent(
                "a.py",
                "if len(commits) == 40:  # one page of git log\n    more()\n",
            ),
            Example::silent("a.js", "if (preview.length === 40) cut(); // git\n"),
            Example::silent("a.sh", "[ ${#sha} -eq 40 ] || [ ${#sha} -eq 64 ]\n"),
            Example::silent("a.sh", "# [ ${#sha} -eq 40 ]\n[ ${#name} -eq 40 ]\n"),
            Example::silent("a.ps1", "if ($sha.Length -in 40, 64) { git show $sha }\n"),
        ],
    },
    needles: &["40"],
    code: |c, out| c.lengths(out),
    shell: Some(|t, _, out| shell::lengths(t, &shell::parts(t), out)),
    sql_lines: false,
    message: |t| {
        format!(
            "`{t}` is true only for SHA-1 object IDs; SHA-256 IDs (the Git 3.0 default) have 64 hex digits"
        )
    },
};

pub(super) static G3205: WidthRule = WidthRule {
    meta: RuleMeta {
        code: "G3205",
        slug: "oid-fixed-width-storage",
        title: "field too small for a SHA-256 object ID",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::Medium,
        default: DefaultState::Off,
        change: change::SHA256,
        explain: "A column of 40 characters or a buffer of 20 bytes holds a SHA-1 object ID, but not a SHA-256 one of 64 hex digits or 32 bytes. Databases then reject the value or cut it, and a buffer overflows or refuses it.\n\n\
                  The declaration must name an object ID (`commit_sha CHAR(40)`, `oid [20]byte`); for a C array only its own name counts. `hash` and `sha1` also name checksums of files, so the confidence is low in a file that never mentions Git, and always for 20 bytes (any SHA-1 digest has that size). A column next to one for SHA-256 is not reported. SQL is also read inside strings and scripts.",
        fixes: &[fix(
            "widen",
            "make room for 64 hex digits (`VARCHAR(64)`) or 32 bytes; stored SHA-1 IDs stay valid",
        )],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                "a.sql",
                "CREATE TABLE builds (\n  id INT,\n  commit_sha CHAR(40) NOT NULL\n);\n",
            ),
            Example::fires(
                "models.py",
                "class Build(Model):\n    commit_sha = CharField(max_length=40)\n",
            ),
            Example::fires("a.rb", "add_column :builds, :sha, :string, limit: 40\n"),
            Example::fires("a.go", "type ObjectID [20]byte\n"),
            Example::fires(
                "a.go",
                "type Build struct {\n\tCommitSHA string `gorm:\"type:varchar(40)\"`\n}\n",
            ),
            Example::fires("a.rs", "struct Entry { oid: [u8; 20] }\n"),
            Example::fires("a.c", "struct entry { char commit_sha[41]; };\n"),
            Example::fires(
                "schema.prisma",
                "model Build {\n  commitSha String @db.Char(40)\n}\n",
            ),
            Example::fires(
                "a.sh",
                "sqlite3 ci.db 'CREATE TABLE builds (sha CHAR(40))'\n",
            ),
            Example::fires(
                "a.ps1",
                "Invoke-Sqlcmd 'ALTER TABLE builds ADD commit_sha CHAR(40)'\n",
            ),
            Example::fires(
                "Makefile",
                "db:\n\tsqlite3 ci.db 'CREATE TABLE builds (sha CHAR(40))'\n",
            ),
            Example::silent(
                "a.sql",
                "CREATE TABLE builds (commit_sha VARCHAR(64), author VARCHAR(40));\n",
            ),
            Example::silent(
                "a.sql",
                "-- commit_sha CHAR(40)\nCREATE TABLE commits (author VARCHAR(40));\n",
            ),
            Example::silent(
                "a.sql",
                "CREATE TABLE files (sha1 CHAR(40), sha256 CHAR(64)); -- git\n",
            ),
            Example::silent(
                "models.py",
                "class Build(Model):\n    git_branch = CharField(max_length=40)\n",
            ),
            Example::silent(
                "a.js",
                "const page = await git.commits({ sha, limit: 40 });\n",
            ),
            Example::silent("a.go", "var nonce [20]byte // git\n"),
            Example::silent(
                "a.c",
                "unsigned char hash[20]; /* of the script, not git */\n",
            ),
            Example::silent(
                "a.cs",
                "repo.AssertVersion(\"1.0.0\", commitId: new string('0', 40)); // git\n",
            ),
            Example::silent(
                "a.c",
                "void git_SHA1Final(unsigned char hash[20], SHA1_CTX *ctx);\n",
            ),
        ],
    },
    needles: &["40", "20]", "(20)", "41]"],
    code: |c, out| c.storage(out),
    shell: None,
    sql_lines: true,
    message: |t| match t.strip_suffix('\u{0}') {
        Some(t) => {
            format!("`{t}` has no room for a SHA-256 object ID (32 bytes, the Git 3.0 default)")
        }
        None => format!(
            "`{t}` has no room for a SHA-256 object ID (64 hex digits, the Git 3.0 default)"
        ),
    },
};

pub(super) static G3206: WidthRule = WidthRule {
    meta: RuleMeta {
        code: "G3206",
        slug: "oid-fixed-width-slice",
        title: "object ID cut to 40 digits",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::Medium,
        default: DefaultState::Off,
        change: change::SHA256,
        explain: "The first 40 digits of a SHA-256 object ID are not the ID. Git takes them for an abbreviation where it accepts one; a comparison with the full ID fails, and a line parser that expects the next field at column 41 reads the rest of the ID. The path of a loose object is wrong in the same way when only 38 digits follow the folder name.\n\n\
                  The rule needs a name that stands for one object ID, on the value or on the variable it is assigned to, or a Git command that prints IDs in front of `cut`, `head -c` or `awk`. It stays silent when 64 or SHA-256 appears within 3 lines.",
        fixes: &[
            fix(
                "whole-field",
                "take the whole field, not a number of digits: `cut -d' ' -f1`, `awk '{print $1}'`, or split at the space or tab",
            ),
            fix(
                "loose-path",
                "do not cut the ID: the loose object path is `${oid:0:2}/${oid:2}`; better, read objects with `git cat-file`",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires("a.sh", "head=$(git ls-remote origin HEAD | cut -c1-40)\n"),
            Example::fires("a.sh", "echo \"${GITHUB_SHA:0:40}\"\n"),
            Example::fires("a.sh", "cat \"$dir/objects/${oid:0:2}/${oid:2:38}\"\n"),
            Example::fires("a.py", "commit = line[:40]\n"),
            Example::fires("a.py", "path = join(objects, sha[:2], sha[2:40])\n"),
            Example::fires("a.js", "const id = headSha.substring(0, 40);\n"),
            Example::fires("a.rb", "sha = line[0, 40]\n"),
            Example::fires("a.ps1", "$head = \"git $($sha.Substring(0, 40))\"\n"),
            Example::fires(
                "Makefile",
                "rev:\n\t@git rev-parse HEAD | cut -c1-40 > rev\n",
            ),
            Example::silent("a.sh", "head=$(git ls-remote origin HEAD | cut -f1)\n"),
            Example::silent("a.sh", "git log --oneline | cut -c1-40\n"),
            Example::silent("a.sh", "echo \"${sha:0:7} ${title:0:40}\"\n"),
            Example::silent("a.py", "title = commit_message[:40]  # git log\n"),
            Example::silent("a.py", "page = commits[:40]  # git log\n"),
            Example::silent("a.py", "path = join(objects, sha[:2], sha[2:])\n"),
            Example::silent("a.ps1", "$short = $sha.Substring(0, 7) # git\n"),
        ],
    },
    needles: &["40", "38", "39"],
    code: |c, out| c.slices(out),
    shell: Some(|t, facts, out| shell::slices(t, &shell::parts(t), facts, out)),
    sql_lines: false,
    message: |t| format!("`{t}` cuts SHA-256 object IDs (64 hex digits, the Git 3.0 default)"),
};

pub(super) static G3207: WidthRule = WidthRule {
    meta: RuleMeta {
        code: "G3207",
        slug: "sha1-object-hashing",
        title: "object ID computed with SHA-1",
        status: PremiseStatus::Enforced,
        severity: Severity::Warning,
        confidence: Confidence::Medium,
        default: DefaultState::Off,
        change: change::SHA256,
        explain: "Code that hashes an object header (`blob <size>`, a NUL byte, the content) with SHA-1 computes the ID the object has in a SHA-1 repository. In a SHA-256 repository the object has another ID, so the result matches nothing.\n\n\
                  The rule needs the header and a SHA-1 computation within 10 lines (5 in shell), and stays silent when SHA-256 is there too.",
        fixes: &[
            fix(
                "hash-object",
                "let Git compute it, in the format of the repository: `git hash-object [-t <type>] --stdin`",
            ),
            fix(
                "both",
                "choose the hash by the repository's object format: SHA-256 uses the same header",
            ),
        ],
        premise: Premise::Script,
        examples: &[
            Example::fires(
                "a.py",
                "h = hashlib.sha1(b\"blob %d\\0\" % len(data))\nh.update(data)\n",
            ),
            Example::fires(
                "a.js",
                "const h = crypto.createHash('sha1');\nh.update('blob ' + data.length + '\\0');\n",
            ),
            Example::fires(
                "a.go",
                "h := sha1.New()\nfmt.Fprintf(h, \"%s %d\\x00\", kind, size)\n",
            ),
            Example::fires(
                "a.sh",
                "{ printf 'blob %s\\0' \"$size\"; cat \"$f\"; } | sha1sum\n",
            ),
            Example::fires(
                "a.ps1",
                "$head = \"blob $($b.Length)`0\"\n$sha = [Security.Cryptography.SHA1]::Create()\n",
            ),
            Example::fires(
                "Makefile",
                "id:\n\t@printf 'blob 0\\0' | shasum | cut -d' ' -f1\n",
            ),
            Example::silent(
                "a.py",
                "h = hashlib.new(algo)  # sha1 or sha256\nh.update(b\"blob %d\\0\" % len(data))\n",
            ),
            Example::silent("a.py", "digest = hashlib.sha1(data).hexdigest()  # git\n"),
            Example::silent("a.js", "log('tree view of sha1 sums');\n"),
            Example::silent(
                "a_test.go",
                "data := compress([]byte(\"blob 5\\x00hello\"))\nr, err := NewReader(data, format.SHA1)\n",
            ),
            Example::silent(
                "a.sh",
                "printf 'blob %s\\n' \"$id\" | git mktree\nsha1sum release.tar\n",
            ),
            Example::silent("a.sh", "git hash-object -t blob \"$f\"\n"),
        ],
    },
    needles: &["sha1", "sha-1", "sha_1", "shasum"],
    code: |c, out| c.hashing(out),
    shell: Some(shell::hashing),
    sql_lines: false,
    message: |_| {
        "this computes a SHA-1 object ID; in SHA-256 repositories (the Git 3.0 default) the object has another ID".into()
    },
};
