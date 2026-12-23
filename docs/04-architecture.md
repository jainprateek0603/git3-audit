# 04 — System architecture

Scope:

- v0.1–v1.0 of the scanner (`scan`), `simulate`, the GitHub Action, the verification system and the corpus pipeline.
- Threat IDs (T*) and weakness IDs (V*) refer to [02-red-team.md](02-red-team.md).
- Rule IDs refer to [05-rules.md](05-rules.md).

---

## 1. Context

```mermaid
flowchart LR
  dev([Developer]) -- "git3-audit scan ." --> tool[git3-audit CLI]
  ci([CI: GitHub Actions / GitLab / other]) -- "Action / binary" --> tool
  tool -- "human / JSON / SARIF / annotations / Code Quality" --> out[(Reports)]
  out -- "upload-sarif@v4" --> gh[GitHub code scanning]
  tool -. "simulate: runs user's tests with Git 3.0 defaults" .-> git[(git binary: system or git-next)]
  upstream[(git.git: tags, BreakingChanges.adoc)] -- "new tag (checked nightly): build WITH_BREAKING_CHANGES" --> gitnext[git-next image]
  gitnext -- "premise tests (release-blocking)" --> tool
  corpus[xtask corpus] -- "library API" --> tool
  corpus -- "tarball API" --> ghapi[(GitHub repos)]
```

**Hard boundary:** `scan` reads files only. It runs no git, no hooks and no repo-provided code, and makes no network calls (T1, T13).

## 2. Quality attributes (design drivers, ranked)

1. **Correctness / precision.** Facts are better than regex, and every premise is verified against real Git (V10, V15).
2. **Safety.** The tool must be safe to run on hostile repos (Part B).
3. **Explainability.** Each finding states what breaks, why, a version-correct fix, and how to silence it.
4. **Determinism.** Same input and tool version give byte-identical output. This is required for snapshots, baselines and SARIF deduplication.
5. **Speed.** ripgrep-class: prefilter, parallel, no git calls.
6. **Portability.** Linux, macOS and Windows; CRLF, pwsh, `\` paths (V18).
7. **Evolvability.** Git's plan can change, so rules carry status and target version (§5.4).
8. **Solo-maintainable.** One package, no DSL, heavy automation.

## 3. Package layout (single package lib + bin, plus `xtask`) — ADR-05

```text
git3-audit/
├─ Cargo.toml                 # MSRV 1.90 · edition 2024 · [lints.rust] unsafe_code="forbid" · panic=unwind
├─ src/
│  ├─ main.rs                 # thin: cli::parse → app::run → ExitCode
│  ├─ lib.rs                  # scan(&ScanOptions) -> ScanReport   (lib API unstable until 1.0)
│  ├─ cli/                    # clap derive: scan, baseline, rules, explain, simulate
│  ├─ config/                 # TOML schema (deny_unknown_fields) + precedence merge
│  ├─ discover/               # safe walker (ignore crate), --files-from, tree facts (bare dirs)
│  ├─ source/                 # SourceFile, LineIndex (CR/LF/CRLF), BOM, lossy decode, Span/Pos
│  ├─ classify/               # FileKind from path rules + shebang
│  ├─ extract/                # FileKind → Vec<ExecutionUnit{Vec<Region>}>
│  │   shell.rs · gha.rs · gitlab.rs · yaml_generic.rs · dockerfile.rs · makefile.rs
│  │   gitconfig.rs · code_strings.rs · markdown.rs(--include-docs)
│  ├─ analyze/                # Region → Facts; Unit → Events
│  │   sh_ast.rs (tree-sitter-bash) · lex_fallback.rs · pwsh.rs · git_call.rs
│  │   file_access.rs · paths.rs (git-dir normalisation) · events.rs (pins, cwd tracking)
│  ├─ rules/                  # mod.rs (registry) · meta.rs · fixes.rs · g31xx_*.rs … g38xx_*.rs
│  ├─ engine/                 # prefilter (Aho-Corasick), rayon scheduling, catch_unwind, sort
│  ├─ suppress/               # inline directives · config ignores · baseline
│  ├─ report/                 # human · json · sarif/ · github · gitlab · summary
│  ├─ simulate/               # env builder · git probe · runner · compare  (v0.3)
│  └─ version.rs              # GitVersion + FEATURE_MIN_VERSION table
├─ premises/                  # one bash script per rule + fixes/ (real-Git verification)
├─ tests/                     # fixtures/ · snapshots (insta) · cli.rs · schema tests
├─ fuzz/                      # cargo-fuzz targets per parser
├─ docker/git-next/           # Dockerfile: upstream tag + WITH_BREAKING_CHANGES=YesPlease
├─ xtask/                     # docs-gen · premise · drift · corpus · schema-export
├─ action.yml                 # composite GitHub Action (v0.2)
├─ action/                    # its scripts and their test
└─ .pre-commit-hooks.yaml
```

Split into a workspace only when a second real consumer appears (for example an LSP server). The corpus uses the lib in-process via `xtask`.

## 4. Runtime pipeline (`scan`)

```mermaid
flowchart TD
  A[CLI + config → Session: EffectiveConfig, enabled RuleSet, Anchor automaton] --> B[Discover: safe walk or --files-from]
  B -->|FileCandidate| C["Load: size cap → read → binary check → BOM/UTF-8 → LineIndex"]
  C --> D[Classify: FileKind]
  D --> E{Prefilter: any anchor of an applicable rule?}
  E -- no --> Z[skip · count]
  E -- yes --> F["Extract: ExecutionUnits → Regions (+SpanMap)"]
  F --> G["Analyze: per Region → Facts (GitCall, CommandCall, FileAccess, Literals); per Unit → Events"]
  G --> H[Rules: check facts/events/literals → RawFinding]
  H --> I["Suppress: rule off → path ignore → inline directive → min confidence → baseline"]
  I --> J["Finalize: map spans → file positions, fingerprints"]
  J --> K[Collect all files → sort by path, line, col, rule]
  K --> L[Report sinks: human / json / sarif / github / gitlab]
  L --> M[Exit code from --fail-on]
```

- Steps C–J run per file in parallel (rayon). Each file runs inside `catch_unwind`; a panic becomes diagnostic `E-INTERNAL` for that file and the scan continues (T5).
- **Diagnostics** (skips, decode issues, parse degradation, internal errors) are separate from findings.
- They go to stderr and into JSON/SARIF `invocations[].toolExecutionNotifications`. They never change the exit code unless `--strict`.

---

## 5. Cross-cutting concerns

### 5.1 Errors

- `thiserror` enums in the lib; `anyhow` only in `main.rs`.
- Config and usage errors → exit 2.
- Per-file I/O or parse errors → diagnostics, never an abort.

### 5.2 Determinism

- Output is sorted.
- No timestamps unless `--timestamps`.
- Rule metadata is static; paths are repo-relative with `/` separators.
- Fingerprints never use `std::hash` (not stable across Rust releases); they use blake3 (ADR-08).

### 5.3 Performance

- **Prefilter.** One Aho-Corasick automaton over all anchors of enabled rules (for example `git`, `.git/`, `refs/`, `{40`, `\{40`, `,40}`, `,40\}`, `4b825dc6`, `e69de29b`, `0000000000000000000000000000000000000000`, `commentchar`, `commentstring`, `prefersymlinkrefs`, `make`, `meson`; matched ASCII case-insensitively). Files with no anchor skip extraction. Most source files in big repos never touch git.
- **Budgets.** 10k files < 1 s; 100k files < 10 s (8 cores). Default 2 MiB per-file cap; 1 MiB per-region parse cap. tree-sitter parses are cancellable via the `ParseOptions` progress callback (tree-sitter ≥ 0.25).
- **Benchmarks.** criterion (parsers) plus hyperfine (end-to-end on pinned big repos) in a nightly, non-blocking job.

### 5.4 Rule packs and target versions (V4)

- Each rule declares `targets: &["3.0"]`. The CLI flag `--target 3.0` is the default.
- Later Git deprecations (3.x, 4.0) become new rules in new packs. The tool and its user base outlive the 3.0 window.
- `RULES_SNAPSHOT` records the upstream inputs: BreakingChanges.adoc blob SHA and git-next tag. It is shown by `--version --verbose` and embedded in JSON/SARIF.

### 5.5 Observability

- `-v` gives per-file skip reasons and per-stage timings; `-vv` adds per-rule timings. All on stderr.
- No logging framework or telemetry dependency.

---

## 6. Static-analysis design

### 6.1 Discovery, loading, encodings, line endings

| Concern | Decision |
|---|---|
| Walker | `ignore::WalkBuilder`: `hidden(false)` (needed for `.github/`, `.husky/`, `.gitlab-ci.yml`); `git_ignore/git_exclude(true)`; `git_global(false)` (a user's global excludes would make results machine-dependent; opt in with `--global-gitignore`); `require_git(false)` (tarballs still honour `.gitignore`); `follow_links(false)`; custom ignore file `.git3-audit-ignore`; `max_filesize` |
| Always pruned | directories **and files** named `.git` (dirs: repo internals, worktree/submodule gitlinks). `--include-git-hooks` opts into `.git/hooks/` only |
| File safety | regular files only, from the entry's own type (no symlink follow): skip FIFOs, sockets, devices, symlinks (T2). Re-check length after read |
| Binary | NUL byte in first 8 KiB → skip (`binary`) |
| Text | strip UTF-8 BOM (offset +3 kept in map). Invalid UTF-8 → lossy decode, `lossy=true`: lines stay exact, columns may shift, so confidence drops one step |
| Lines | `LineIndex` treats LF, CRLF and lone CR as terminators (SARIF semantics); `\r` is never part of line content |
| Columns | internal byte offsets; output 1-based **Unicode code points** (`columnKind: unicodeCodePoints`) |
| Paths | repo-relative, `/` separators, NFC-normalised; control chars escaped in human output (T8) |
| Bare repos in tree | a dir containing `HEAD` + `objects/` + `refs/`, not named `.git` → a `TreeFact::BareRepo` (rule G3602); its `objects/` subtree is skipped |
| `--files-from <file\|->` | explicit list (e.g. CI's changed files); the same safety checks apply. The list only narrows the walk, so no listed path is opened by its own name: links, devices, `.git`, ignore files and the size cap work as always. Paths are relative to the scan root or absolute; `..` is resolved in the text. Separator: NUL if the list has one, else newline (CRLF, Git's quoted names, a BOM and UTF-16 are read). On Windows `\` separates and case is ignored. Not scanned and counted: `missing` (deleted), `directory`, `excluded`, `outside-root` (also named on stderr) |

### 6.2 Classification and extraction

**Classification** (first match wins; table-driven and unit-tested):

| FileKind | Matches |
|---|---|
| `GhaWorkflow` / `GhaAction` | `.github/workflows/*.y{a,}ml` / any `action.y{a,}ml` with `runs:` |
| `GitlabCi` | `.gitlab-ci.yml`, `*.gitlab-ci.yml` |
| `CiYaml(provider)` | `.circleci/config.yml`, `azure-pipelines*.yml`, `bitbucket-pipelines.yml`, `.travis.yml`, `.drone.yml`, `.woodpecker*`, `.buildkite/*.yml` |
| `GenericYaml` | other `*.yml`/`*.yaml`. Only keys `run`, `script`, `before_script`, `after_script`, `command(s)`, `entrypoint`, `shell` are treated as shell |
| `Dockerfile` | `Dockerfile`, `Dockerfile.*`, `*.Dockerfile`, `*.dockerfile`, `Containerfile*`; not when the extension is a script or source language (`dockerfile.rs`) |
| `Makefile` | `Makefile`, `makefile`, `GNUmakefile`, `*.mk` |
| `Shell` | `*.sh`, `*.bash`, `*.ksh`, `*.zsh` (parsed as bash, confidence −1), `*.bats`, `.envrc`; hook names under `.githooks/`, `.husky/` (husky hooks have **no shebang**), `hooks/`; shebang sh/bash/dash/ksh/zsh |
| `Pwsh` / `Cmd` | `*.ps1`, `*.psm1` / `*.cmd`, `*.bat` (`cmd` and `bat`: Git calls only) |
| `GitConfig` | `.gitconfig`, `*.gitconfig`, `gitconfig`, `.config/git/config` |
| `Code(lang)` | py, js/ts/jsx/tsx/mjs/cjs, go, rb, rs, java/kt/scala/groovy/gradle, `Jenkinsfile`, cs, php, pl, sql, prisma, c/cpp |
| `Docs` | md, rst, adoc, txt. Skipped unless `--include-docs`, which scans fenced `sh`/`bash`/`shell`/`console` blocks |

**Execution units.** Sequence rules (G3301, G3701, G3702) need "same filesystem, same shell session, in order". A unit is the scope where that holds.

| Source | Unit | Region order |
|---|---|---|
| shell script | whole file | — |
| GHA workflow | one per job | `steps[*].run` in order. Shell from `steps.shell` → `defaults.run.shell` → runner OS (`windows-*` ⇒ **pwsh**). `shell: python` ⇒ Python region |
| GHA composite action | `runs.steps` | in order |
| GitLab | one per job | `default.before_script` + job `before_script` + `script` + `after_script`. Hidden/template jobs (`.foo:`) are their own units. Aliases are **not expanded** (ADR-03); analysed where defined |
| Dockerfile | one per stage (`FROM`) | `RUN` in order; `SHELL` switches lexer; BuildKit `RUN --mount=…` flags stripped; heredoc `RUN <<EOF` bodies extracted |
| Makefile | one per target recipe, one per `$(shell …)` and `VAR != …` | recipe lines with their `\` continuations, each in a new shell session; one region for the whole recipe with `.ONESHELL`. See below |
| code file | whole file | string literals; list-form argv (Python/JS/Go/Ruby/Groovy) |

**Regions** carry `lang`, `text` and a `SpanMap`: a piecewise-linear map from region byte ranges to file byte ranges.

- YAML block scalars: one segment per line (de-indented).
- Plain scalars: one segment.
- Folded and plain multi-line scalars: one segment per source line; fold separators unmapped.
- Quoted scalars: each escape (`''`, `\t`, `\x41`) is its own segment pointing at the escape's source bytes.
- Every map is **built by re-deriving the value from source and checked against the parser's value** ([Spike 2](spikes/02-saphyr-yaml.md)). Only a mismatch maps the whole region to the scalar start, marked `approx` (confidence −1).

**Pre-parse normalisation** is always **length-preserving**, so spans never shift:

- GHA `${{ … }}` is replaced by a same-length identifier (`_GHAEXPR___…`). tree-sitter-bash would otherwise error on it.
- Dockerfile flags are blanked.

**Makefiles** are the exception: `make` rewrites a recipe before the shell sees it, so the region holds the rewritten text and the `SpanMap` has a segment for each change.

- Dropped: the tab (or `.RECIPEPREFIX`) of every recipe line, `@`, `-`, `+`, and a leading variable that only silences the command (`$(Q)git …`).
- `$$` → `$`; `$(VAR)` → `${VAR}`; `$(MAKE)` → `make`; `$(RM)` → `rm -f`; automatic variables and function calls → an unknown variable. Values of other make variables are not looked up.
- `target: ; cmd` is a recipe line. Both branches of `ifeq` are read. `SHELL = pwsh` makes the recipes PowerShell; a file with several different `SHELL` values is read as shell.
- A `define` block is a recipe when a recipe runs it, or when all its lines start like recipe lines. One with rules in it is a template for `$(eval …)` and is read as a Makefile with one more level of `$`. Exported blocks, blocks named like a help text, and all others are text.

YAML is read through **`saphyr-parser` events** (ADR-03):

- iterative, with a key-path stack;
- scalar events carry spans;
- alias events are recorded but never expanded;
- limits: depth ≤ 64, events ≤ 1,000,000, file ≤ 2 MiB (T3).

Spike 2 (2026-12-10) confirmed span fidelity with conditions: `Marker` indexes are chars (convert to bytes); quoted span ends overshoot (find the closing quote); spans start at `!tag`/`&anchor`. saphyr is strict YAML 1.2, so a file it rejects goes to the coverage footer and a line-based extractor for shell keys.

### 6.3 Analysis: from text to facts

**Shell AST (ADR-02).** tree-sitter-bash nodes used:

- `command` (`command_name`, args), `variable_assignment` prefixes;
- `redirected_statement` / `file_redirect` (`<`, `>`, `>>`, `<>`, fd forms) and `heredoc_redirect`;
- `command_substitution` and `subshell` (recursed);
- `pipeline` / `list`;
- word nodes (`word`, `string`, `raw_string`, `concatenation`, `simple_expansion`, `expansion`).

**PowerShell** (`pwsh.rs`) has a hand-written reader for `.ps1` files, `shell: pwsh`/`powershell` steps and PowerShell `RUN` lines. It gives the same facts as the shell walker:

- commands and arguments with all quoting forms, backtick escapes and continuations, here-strings, comments, `&` and `.` calls, pipelines, script blocks and `$( … )`;
- `$env:X = …`, `Set-Item Env:X` and `[Environment]::SetEnvironmentVariable` as exports; `Set-Location`, `Push-Location` and `Pop-Location` as `cd`, `pushd` and `popd`;
- file cmdlets and their aliases, redirections and `[IO.File]` methods as file accesses, `Join-Path` included;
- regexes of `-match`, `-replace`, `-split`, `switch -Regex`, `Select-String`, `[regex]` and `ValidatePattern` as patterns.

A variable is known only if all its assignments in the file give the same value; parameters are unknown. Text the reader cannot parse is lexed as before, and its facts are degraded.

`comment` nodes are skipped. `heredoc_body` is skipped unless the heredoc feeds `sh`/`bash`, in which case it becomes a nested region.

A statement under an `ERROR`/`MISSING` node is re-read by `lex_fallback` (quote-aware split on whitespace and `; & |`), and its facts are marked `Degraded` (confidence −1, V10/R3).

zsh-only expansions (`${${x}:h}`, `${(f)x}`) are never valid bash, and one of them can turn the next hundred lines into a string. When a parse has errors, they are masked at the same length and the text is parsed again.

**Sourced files.** A shell script inherits settings from the files it sources (`. ./lib.sh`, `"$(dirname "$0")/x.sh"`): pinned branch, object format, `safe.bareRepository`, and whether a helper makes a bare repository. They are read only when a rule asks, from the scanned tree only, without symlinks, at most 16 files and 4 levels deep. The path is tried from the script's directory and from each parent up to the root.

**Facts:**

```rust
pub struct Facts { git_calls: Vec<GitCall>, commands: Vec<CommandCall>, accesses: Vec<FileAccess>,
                   literals: Vec<Literal>, quality: ParseQuality }

pub struct GitCall {            // one invocation of git, however spelled
    span: Span, via: Via,       // Shell | DashedForm(git-whatchanged) | ListForm(lang) | StringCmd
    env: Vec<(String, Word)>,   // GIT_DIR=… GIT_DEFAULT_HASH=… prefixes
    globals: GitGlobals,        // -C, -c k=v, --config-env, --git-dir, --work-tree, --bare, --namespace, …
    sub: Option<Word>,          // "whatchanged", "init", …
    args: Vec<Word>,
}
pub struct Word { text: Option<String> /* None when dynamic */, span: Span, parts: Vec<WordPart> }

pub enum AccessMode { Read, Write, Append, Delete, Move, List, Exists }
pub struct FileAccess { span: Span, path: PathExpr, mode: AccessMode, via: AccessVia /* Redirect | Cmd | Api */ }
pub struct PathExpr { raw: String, git_rel: Option<String> /* "refs/heads/main", "HEAD", … */, dynamic: bool }
```

**Spelling coverage for `git`** (data tables, unit-tested):

- **Prefix commands unwrapped:** `command`, `builtin`, `exec`, `env [-i] [-u X] [A=B…]`, `sudo [opts]`, `doas`, `time`, `nice [-n N]`, `nohup`, `timeout <dur>`, `stdbuf`, `xargs [opts]`.
- **Executable recognised as:** `git`, `git.exe`, `*/git`, `$GIT` / `${GIT:-git}` (confidence −1), and dashed `git-<sub>`.
- **Global options** (arity from git(1)): `-C <p>`, `-c <k=v>`, `--config-env=<k=e>`, `--exec-path[=p]`, `--git-dir[= ]p`, `--work-tree[= ]p`, `--namespace[= ]n`, `--bare`, `-p`, `-P`, `--no-pager`, `--paginate`, `--no-replace-objects`, `--no-lazy-fetch`, `--no-optional-locks`, `--no-advice`, `--literal-/glob-/noglob-/icase-pathspecs`, `--attr-source=`, `--list-cmds=`, `-v`, `-h`, `--*-path`.
- An unknown leading option ends global parsing and lowers confidence.

**File-access commands** (table with argument roles):

- Read: `cat`, `head`, `tail`, `grep`/`rg`, `awk`, `cut`, `wc`, `sort`, `source`/`.`, `read … <`
- Write: `sed -i`, `tee`, `touch`, `mkdir`, `install`
- `cp` (Read src + Write dst); `mv` (Move); `rm`/`unlink` (Delete)
- List: `ls`, `find`, `tree`
- Exists: `test`/`[`/`[[` with `-e -f -d -s -r -L`
- Redirects: `<` Read, `>`/`>>` Write/Append

**Git-dir path normalisation** (`paths.rs`) turns many spellings into `git_rel`. Recognised roots:

- `.git`, `./.git`, `*/.git`;
- `$GIT_DIR`, `${GIT_DIR}`, `${GIT_DIR:-.git}`;
- `$(git rev-parse --git-dir|--git-common-dir|--absolute-git-dir)` and backtick forms;
- **`$(git rev-parse --git-path X)`**, which still yields a file path.

Code-language joins of literals, such as `os.path.join(r, ".git", "HEAD")`, `Path(".git") / "refs"` and `path.join(d, '.git', 'HEAD')`, are handled with confidence medium.

**Unit events and pins** (`events.rs`) feed the sequence rules:

```text
Init{dir, bare, pins}   Clone{dir, bare|mirror}   RemoteAdd{name,url}   Fetch{remote,dir}   Pull{…}
Push{remote, refspecs, dir}   BranchCreate{name}   BranchRef{name, span, ctx}   Cd{dir}   ConfigSet{key,value,scope}   EnvSet{key,value}
```

- `pins.object_format` is set by any of: `--object-format=`, `-c init.defaultObjectFormat=`, `GIT_DEFAULT_HASH` (prefix or earlier `export`), or an earlier `git config [--global|--system] init.defaultObjectFormat`.
- `pins.ref_format` is set the same way, with **both** name generations.
- `pins.branch` is set by `-b`, `--initial-branch`, `-c init.defaultBranch`, an earlier `config … init.defaultBranch`, or a later explicit `checkout -b master` / `switch -c master` / `branch -m master`. The latter are `BranchCreate` events that legitimise `master`.
- **cwd tracking:** symbolic cwd per statement. `cd`/`pushd`/`popd` update it; `( … )` scopes it; `git -C X` overrides it per call. An unknown dir compares as "maybe" (confidence medium); provably different literal dirs suppress the finding.

**Worked example (G3301):** `git init site && cd site && … && git push origin master`.

1. `Init{dir:"site", pins.branch: none}`
2. `Cd{"site"}`
3. `Push{refspecs:["master"]}` with `dir == "site"`
4. → finding at the push. Related location: the init. Message: "under Git 3.0 this repo's first branch is `main`".

### 6.4 Rule engine and rule API (ADR-06)

```rust
pub trait Rule: Send + Sync {
    fn meta(&self) -> &'static RuleMeta;
    fn check(&self, file: &FileCtx<'_>, unit: &UnitCtx<'_>, sink: &mut Sink);
}
pub struct RuleMeta {
    code: &'static str, slug: &'static str, title: &'static str, category: Category,
    change: ChangeRef,            // what 3.0 does + BreakingChanges section URL (no per-item anchors)
    status: PremiseStatus,        // Enforced | Announced | Proposed | AlreadyBroken{since:"2.51"}
    severity: Severity,           // Error | Warning | Note       (impact if true)
    confidence: Confidence,       // High | Medium | Low          (probability true) — ADR-10
    kinds: &'static [FileKind], anchors: &'static [&'static str], targets: &'static [&'static str],
    default_enabled: bool, explain_md: &'static str, fixes: &'static [FixTemplate],
    examples: &'static [Example], premise: Premise /* Script("G3101.sh") | NotApplicable(reason) */,
}
```

- **Rule families:**
  - fact rules (GitCall / FileAccess);
  - sequence rules (unit events);
  - literal rules (regex over string or regex literals, or raw lines for given kinds);
  - config rules (gitconfig keys, `git config` calls, `-c` pairs, aliases that invoke removed commands);
  - build rules (Dockerfile stage facts);
  - tree rules (`TreeFact`).
- **Registry:** an explicit `static RULES: &[&dyn Rule]` (no link-time magic). A test asserts:
  - unique codes and slugs;
  - complete metadata;
  - ≥ 3 positive and ≥ 3 negative examples;
  - a premise present or justified;
  - every fix carries `min_git`.
- **As built (2026-12-22):** `category` follows from the code; `explain_md` is `explain`; `kinds` and `targets` wait for a rule that needs them. `rules`, `explain` and `docs/rules/` (`cargo xtask docs-gen`) are rendered from the metadata by `rules/doc.rs`.
- **As built (2026-12-23):** `default_enabled` is `default: DefaultState` (`On`, `Note`, `Off`). `Policy` resolves it with the config, so reports, baselines and ignore checks see one answer: a rule that is off did not run, and one in the state `Note` reports notes. `Rule::anchors` adds prefilter texts only while the rule runs. Tree rules implement `check_tree` and place their finding in a file of the folder; their examples list files.
- **Confidence adjustments are mechanical.** Base comes from metadata. Subtract one step each for `Degraded` facts, `lossy` or `approx` spans, dynamic words in decisive positions, and "maybe-same-dir" sequence matches. Then filter by `--min-confidence` (default `medium`).

### 6.5 Fix model: version-aware (V16, ADR-11)

```rust
pub struct FixTemplate { id: &'static str, text: &'static str, replacement: Option<&'static str>,
                         min_git: GitVersion, portable: bool, note: Option<&'static str> }
```

- **Selection.** With `min_git_version` (config or `--min-git`, default `2.25`, Ubuntu 20.04's Git), show the **best fix that works on that version**. Others are listed under "also".
- **Portable variants** use `git -c <key>=<value> <cmd>`. Every Git ignores unknown config keys, and old Git already behaves as the pin requests.
- **Ordering.** An exported `GIT_DEFAULT_HASH`/`GIT_DEFAULT_REF_FORMAT` beats any `-c` pin; only flags beat env (research §3). So the flag form (`--object-format=sha1`) comes first whenever `min_git` allows it (≥ 2.27); otherwise the `-c` form does.
- Ref-format pins set **both** names: `-c init.defaultRefFormat=files -c init.defaultRefStorageFormat=files`.

Feature floor table in `version.rs`. Each row is the first release tag whose source contains the feature (checked against `git/git` tags on 2026-12-08 ✓):

| Feature | Min Git |
|---|---|
| `replace --convert-graft-file` | 2.18 |
| `branch --show-current` | 2.22 |
| `rev-parse --show-object-format` | 2.25 |
| `init --object-format` | 2.27 |
| `init -b/--initial-branch`, `init.defaultBranch` | 2.28 |
| `GIT_CONFIG_COUNT` | 2.31 |
| `GIT_CONFIG_SYSTEM` | 2.32 |
| `name-rev --annotate-stdin` | 2.36 |
| `safe.bareRepository` | 2.38 |
| `pack-redundant` dies without `--i-still-use-this` | 2.41 |
| `init --ref-format`, `rev-parse --show-ref-format`, `GIT_DEFAULT_REF_FORMAT` (value `files` only) | 2.44 |
| reftable backend (`--ref-format=reftable`) | 2.45 |
| `init.defaultObjectFormat`, `init.defaultRefFormat` | 2.47 |
| `whatchanged` dies without `--i-still-use-this` | 2.51 |
| `ls-remote --show-object-format`, `--ref-storage-format`, `init.defaultRefStorageFormat`, `GIT_DEFAULT_REF_STORAGE_FORMAT` | 2.98 |

Fix verification: `premises/fixes/<rule>.sh` runs each replacement on **git-min** (Git 2.25 from the `ubuntu:20.04` image, equal to the default `--min-git`) and on **git-next**.

### 6.6 Suppression, baseline, fingerprints (V19, T9)

| Mechanism | Syntax / behaviour |
|---|---|
| Inline | `git3-audit: ignore[G3101,refs-file-write] <reason>` on the finding's line, or alone on the previous line. Matched in any comment syntax (`#`, `//`, `--`, `;`, `REM`, `<!-- -->`). A blank `ignore` without IDs gives a note. `--deny-blanket-ignores`: an error for each one in a scanned file and exit 1 for any `--fail-on`; it still hides findings, the counts say so |
| File | `git3-audit: ignore-file[IDs]` within the first 10 lines |
| Config | `[[ignore]] rules=[…] paths=[globs] reason="…"`; `[rules] G3204="off"` or `{severity="note"}` |
| Ignore file | `.git3-audit-ignore` (gitignore syntax) for whole paths |
| Baseline | `git3-audit baseline -o .git3-audit-baseline.json`; `scan --baseline <file>` hides matches and counts them. JSON v1 ([schema](schema/baseline-v1.json)), sorted, diff-friendly. Notes below |
| Hygiene | `--report-unused-ignores`: a warning for each directive, `[[ignore]]` entry, or ID or path in one that matches no finding; the exit code stays; `--no-inline-ignores` and `--config <trusted>` for audits of untrusted PRs |
| Transparency | footer and JSON report counts per suppression mechanism |

**Fingerprint (ADR-08):**

- Value: `blake3("v1\0" + code + "\0" + path + "\0" + normalize(line_text) + "\0" + occurrence_idx)`, first 16 bytes, hex.
- `normalize` = trim + collapse whitespace.
- `occurrence_idx` = index among identical `(code, normalized_line)` pairs in the file.
- Stable under line moves; changes when the offending line changes (intended).
- Emitted as SARIF `partialFingerprints["git3-audit/v1"]` and used by baselines.

**Baseline notes (2026-12-23):**

- An entry is `{path, code, fingerprint}` on one line, without a line number, so moved code changes nothing in the file. All three must match. Equal lines have one entry each: with one more of them than before, one is reported (the last).
- The baseline holds what `scan` would report: nothing that is ignored or below the confidence limit. All severities are in it.
- It comes last. A finding that an ignore or the confidence limit hides is counted there, and its entry still counts as found.
- An entry is *fixed* when its rule ran and its file was read, or is gone, without the finding. An edited line is one fixed and one new. With `--files-from`, only entries for listed files are judged. Fixed entries are counted in every report and never fail the run.
- `scan` never looks for the file itself, because a pull request could change it (T9). A missing or invalid file, or a newer `schema_version`, is exit 2. `baseline` overwrites only a file that is a valid baseline.
- All reports are built from the findings that are left, and so is the exit code. SARIF writes baselined findings only with `--sarif-suppressed` (kind `external`). It does not use `baselineState`, which describes the difference between two SARIF runs.

**Ignore check notes (2026-12-23):**

- Every ignore that covers a finding is in use, also when another one hides it already: removing two that overlap must not make a finding appear.
- Nothing is said about rules that are off, about config entries for crashed files, and, with `--files-from`, about config entries at all (a note says so).
- In source code, an unused directive inside a string or quoted in another comment is a test input or documentation. Both checks skip it.
- These are diagnostics, with a `level` in JSON and SARIF. In the GitHub report they are in the log and as counts in the step summary, not annotations.

---

## 7. Reporting (V13, V14)

- **Sinks:** `--report <fmt>[=<path>]`, repeatable. Default is `human` to stdout. All diagnostics go to stderr.

| Format | Notes |
|---|---|
| `human` | annotate-snippets (rustc style), colour via anstream (`NO_COLOR`, `CLICOLOR_FORCE`, TTY). Grouped by file. Each finding shows: what/why, the chosen fix, `explain G3xyy`, and how to ignore. Footer: counts, coverage (files per kind, skipped by reason, degraded parses), suppressed counts, and "0 findings ≠ ready → `git3-audit simulate -- <tests>`" (V20) |
| `json` | `schema_version: 1`. Contains `tool{name,version,rules_snapshot}`, `summary`, `findings[]{code,slug,severity,confidence,status,path,start{line,column},end,message,snippet,fix{id,text,replacement,min_git},also[],related[],fingerprint}`, `diagnostics[]` (with `level`). `summary` counts suppressed findings per mechanism, `baseline` entries, and unused and denied ignores. A JSON Schema is published and tested. Frozen at v1.0 |
| `sarif` | SARIF 2.1.0; mapping below; validated against the vendored official schema ([tests/sarif](../tests/sarif/README.md)) in tests |
| `github` | `::error\|warning\|notice file=,line=,endLine=,col=,endColumn=,title=::msg` with toolkit escaping. Top 10 per level, severity-sorted, plus a notice with the number not shown. The text report comes first, wrapped in `::stop-commands::<random>` (T6). A markdown table goes to `$GITHUB_STEP_SUMMARY` (escaped, T7). Notes below |
| `gitlab` | Code Quality JSON (`description, check_name, fingerprint, severity, location.path, location.lines.begin`). error→`major`, warning→`minor`, note→`info`. Notes below |

**SARIF mapping:**

| SARIF field | Value |
|---|---|
| `runs[0].tool.driver` | `name`, `semanticVersion`, `informationUri`, `rules[]` = all enabled rules, `properties` = rules snapshot |
| rule | `id`=code, `name`=slug, `shortDescription`=title (≤1024), `fullDescription` (≤1024, truncated), `help.text/markdown`, `helpUri`, `defaultConfiguration.level` |
| rule `properties` | `tags` (`git3`, category, status), `precision` = the rule's confidence (high/medium/low), `problem.severity` (error/warning/recommendation). **No** `security-severity` |
| result | `ruleId`, `ruleIndex`, `level`, `message.text` (what breaks, the fix, a link to each related location), `locations[0]` (URI relative to the repository root, `uriBaseId: "%SRCROOT%"`, `/`, percent-encoded), `region` (1-based; `endColumn` exclusive), `relatedLocations` (e.g. the culprit `git init`), `partialFingerprints`, `properties.confidence` |
| suppressed result | only with `--sarif-suppressed`: `suppressions[0]` with `kind` `external` (config, baseline) or `inSource` (directive) and the reason as `justification`. The counts are always in the run's `properties` |
| run | `columnKind: "unicodeCodePoints"`, `originalUriBaseIds` (described, no absolute path), `automationDetails.id` = `--sarif-category` + `/`, `invocations[0]` with notifications, `properties` with coverage, suppressed and dropped counts |
| guards | > 25,000 results or > 10 MB as gzip (measured; 9 MB is the target, the upload action adds fingerprints) → drop suppressed results first, then the least severe, then the least confident. A `github-limits` notification, `properties.droppedResults` and stderr say how many and why. Above 5,000 results a warning says that GitHub shows only the most severe 5,000 |

**SARIF notes (2026-12-22):**

- Limits re-checked on [GitHub's SARIF page](https://docs.github.com/en/code-security/reference/code-scanning/sarif-files/sarif-support): 10 MB gzip, 20 runs, 25,000 results per run (5,000 shown, by severity), 25,000 rules, 100 extensions, 1,000 locations per result (100 kept), 20 tags per rule (10 kept), names ≤ 255 and descriptions ≤ 1,024 characters. Only results and size can be reached; the others are fixed by design or tested.
- GitHub's list of supported properties has no `suppressions`, so a suppressed result would become an open alert. That is why they are opt-in.
- GitHub matches alerts by `primaryLocationLineHash` only. The `upload-sarif` action adds it; the REST API does not. Our own key stays for other tools and baselines.
- The repository root is the nearest folder with a `.git` entry (looked up, never read); without one, the scan root. A finding's fingerprint still uses the path from the scan root.
- Repository text in a message cannot form a link: `[` and `]` are escaped where `](` occurs. Braces are not doubled as the standard asks for, because no result uses `arguments` and GitHub does not document undoing it.

**GitHub notes (2026-12-23):**

- Limits: the runner keeps 10 annotations per level and step and 4,096 characters per message (not documented; read in its [source](https://github.com/actions/runner/blob/main/src/Runner.Worker/ExecutionContext.cs)). When findings are left out, the line that says so uses one of the 10 notices. A finding on several lines has no columns, because the runner removes them.
- Step summary: GitHub drops the [whole summary of a step above 1 MiB](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-commands). We append and stop at 1,000,000 bytes, counting what the file already holds; the most severe findings come first and a line says how many are missing. No room at all is a warning on stderr. Without `GITHUB_STEP_SUMMARY` (outside Actions) the output is the same and a note on stderr says that no summary was written.
- Commands: the runner reads stdout and stderr, takes `::name::` at the start of a line (after white space) and the old form `##[name]` anywhere in it. So stderr text escapes both, `--report human` is wrapped in `stop-commands` when `GITHUB_ACTIONS=true`, and JSON and SARIF write `##[` as `#\u0023[` (same value). The token comes from the operating system's random source, so this report is the one that is not byte-identical between runs.
- Markdown: repository text stands only in code spans, where links, HTML, mentions and emoji do nothing. A backtick or `|` in it is shown as `\u{60}` or `\u{7c}`. Tests parse the summary of hostile names and contents; a sample was also rendered with GitHub's own Markdown API.
- Control, invisible and text-direction characters are shown as `\u{…}` (T8). Only the `file` property keeps the exact name, percent-encoded.

**GitLab notes (2026-12-23):**

- Read in [GitLab's documentation](https://docs.gitlab.com/ci/testing/code_quality/): required are the six fields above; severities are `info`, `minor`, `major`, `critical`, `blocker`; the file is one array without a BOM; paths are relative and do not start with `./`. We write nothing else and never `critical` or `blocker`.
- Tiers: merge request reports in all tiers, the pipeline tab from Premium, the Changes view only in Ultimate.
- Size: no limit is documented for this report. `ci_max_artifact_size_codequality` is 0 by default, so the [general artifact limit](https://docs.gitlab.com/administration/cicd/limits/) applies (100 MB by default). At less than 1 KB for a usual finding nothing is dropped. A message is cut at 1,024 characters, and at most 3 related places are named.
- The [parser](https://gitlab.com/gitlab-org/gitlab/-/blob/master/lib/gitlab/ci/parsers/codequality/code_climate.rb) stops without an error at the first object that does not fit its schema, and keeps one finding per fingerprint. A finding is *new* or *fixed* by its fingerprint alone.
- Fingerprint: the finding's own when the repository root is scanned. For a subfolder it is hashed with the folder, because GitLab combines the reports of all jobs and equal files in two folders would become one. So a finding gets another fingerprint when the job scans another folder.
- `description` holds the rule ID, because the merge request does not show `check_name`. One part of GitLab's interface shows it as plain text, another as sanitised Markdown. So repository text stands in code spans, as in the step summary, and `%{` is written `%\u{7b}`: the merge request widget replaces or removes `%{name}`.
- `location.path` is the exact name. GitLab's [serializer](https://gitlab.com/gitlab-org/gitlab/-/blob/master/app/serializers/codequality_degradation_entity.rb) removes `^./` with a dot that is not escaped, so a top folder with a name of one character may be missing from the path it shows. We do not work around it.
- Suppressed and baselined findings are left out: the format has no field for them.
- Not done: an upload to a real GitLab project. The rendering is read from the source of GitLab.

**Exit codes (`scan`):** 0 = nothing at or above `--fail-on` (default `error`); 1 = findings at or above the threshold (known ones in the baseline do not count), or an ignore that `--deny-blanket-ignores` rejects; 2 = usage, config or strict-mode I/O error; 3 = internal error.

---

## 8. `simulate` mode (V11, V12)

### 8.1 Environment builder

`git3-audit simulate [--git BIN] [--only|--without sha256,reftable,main,bare] [--compare] -- CMD…`, or `git3-audit simulate [--only|--without …] --print-env sh|pwsh|github`

**Design rule:** emulate a **compiled-in default**, which ranks below every config scope. Anything stronger would override the scripts' own pins and report already-fixed scripts as broken: env vars beat `-c`, and `GIT_CONFIG_COUNT` beats config files (research §3, tested).

| Aspect | Faithful: key in a system-scope file (both generations where renamed) | Needs Git | Fallback on older Git (marked *approximate*) |
|---|---|---|---|
| main | `init.defaultBranch=main` | 2.32 | — |
| bare | `safe.bareRepository=explicit` | 2.38 | — |
| sha256 | `init.defaultObjectFormat=sha256` | 2.47 | `GIT_DEFAULT_HASH=sha256`; beats the scripts' config and `-c` pins |
| reftable | `init.defaultRefFormat=reftable` + `init.defaultRefStorageFormat=reftable` | 2.47 | `GIT_DEFAULT_REF_FORMAT=reftable` on 2.45–2.46; same caveat |

- **Mechanism.** The tool writes a temp config file: the 3.0 defaults first, then `[include] path = <original system config>`. It points `GIT_CONFIG_SYSTEM` at that file (Git ≥ 2.32).
  - The original path is the existing `GIT_CONFIG_SYSTEM`, or else the output of `GIT_EDITOR=echo git config --system --edit` (tested on Git for Windows), or else `git var GIT_CONFIG_SYSTEM`. A relative path is made absolute; an empty one or `/dev/null` is not included.
  - `git config --system` reads and writes the temp file during the run: writes do not reach the machine, and a read shows the original settings only with `--includes`.
  - Machine settings (credential helpers, `core.autocrlf`) keep working and still override the defaults, as they would over 3.0's compiled-in values.
  - System scope counts as protected config, so `safe.bareRepository` is honoured (tested).
- **Precedence.** Flags, env vars, `-c`, repo and global config all still win, exactly as on a real 3.0 (tested on 2.55).
- **Self-check.** Before running `CMD`, the tool creates a scratch repo under the built env. It asserts that each enabled aspect took effect: hash, ref format, branch name, bare refusal. Otherwise it refuses rather than silently simulating nothing. This replaces trust in the version string, which is unreliable for vendor builds.
  - It runs twice. First without any user or machine setting: this proves the mechanism. Then in the environment of `CMD`: a default that is not in effect there must have a cause the tool can name (a variable, or a key in a config file), and the notice says so. Git for Windows, for example, can set `init.defaultBranch=master` in its system config.
  - An unparseable version (`2.55.GIT`) counts as new; the self-check decides.
- **Not available** on this Git (table above): the notice says "NOT simulated" with the reason. If `--only` names such an aspect, or none is left, the tool refuses. A default that is already compiled in is reported as such.
- **Fallback variables.** The tool sets `GIT_DEFAULT_REF_FORMAT`, the old name: 2.98 still reads it, and a script that sets the new name wins over it. A variable the user has already set is a pin and stays.
- **Lost by** `GIT_CONFIG_NOSYSTEM=1` (common in test harnesses) and by env scrubbing. If the parent env already sets `GIT_CONFIG_NOSYSTEM`, the tool warns and uses the env fallback, which exists for `sha256` and `reftable` only. In both cases faithful mode (§8.3) is the answer.
- **`--print-env sh|pwsh|github`** prints the env for manual use, after the same self-check. Nothing is printed when it fails.
  - The config file is in a new directory (`git3-audit-env-…`) in the temp directory, for `github` in `$RUNNER_TEMP`, so that it outlives the tool and later steps see it (`>> "$GITHUB_ENV"`). The tool removes it only when it fails. The commands that undo everything go to stderr, with the old value of a variable that was set.
  - **Quoting.** `sh`: single quotes, `'\''` for a quote. `pwsh`: single quotes, and every character outside printable ASCII as `[char]0x…`, because PowerShell decodes program output with the console code page, splits it into lines and reads typographic quotes as `'`. `github`: `NAME<<delimiter` with a random delimiter.
  - It refuses `--git`, which sets no variable but `PATH`. It also refuses (as does `--compare`) when `GIT_CONFIG_SYSTEM` already names a file of this tool: the defaults of the first call would stay on, whatever `--only` says.

### 8.2 Runner and compare

- The child inherits stdio; the tool returns the child's exit status.
- Tool errors use 125, also for wrong options; "cannot execute" uses 126; "not found" uses 127 (the `env`/`timeout` convention). A command ended by a signal gives 128 + number.
- **Signals.** The tool outlives Ctrl-C and removes its temp files after the child has ended. It passes SIGTERM and SIGHUP on to the child. Signals that were ignored at the start stay ignored (`nohup`; Linux only). Crates: `signal-hook` and `rustix` on Unix, `ctrlc` on Windows, because `unsafe` is forbidden here.
- **Windows.** The tool looks the command up through `PATH` and `PATHEXT` (not in the current directory) and starts the file directly. The standard library quotes arguments for `.cmd` and `.bat` files and refuses what it cannot quote, so nothing is injected. A script without a program (`test.sh`) gives 126 and a hint. `bash.exe` and `wsl.exe` of Windows start WSL, which does not get the environment: warning.
- All notices go to stderr, before the child starts; stdout belongs to the child.
- `--compare` runs the command twice: in the unchanged environment, then in the 3.0 env (or with the Git of `--git`). The user is responsible for the command being idempotent; a warning says so before the first run.
  - Exit status: 0 passes twice, 1 passes today and fails under 3.0, 2 fails twice, 3 fails only today. 125–127 are tool errors as above. The statuses of the command are in the report on stderr. When the run of today fails, the report says that Git 3.0 is not the cause.
  - All checks are done before the first run. They include the defaults of the first run: when both runs have the same ones (pins, or a Git that is already new), a warning says that the comparison shows nothing, and a failure is not blamed on Git 3.0.
  - Both runs get the same input: the terminal, or nothing. The first run would use up a pipe.
  - A signal, or a command that ends with the status of Ctrl-C (130, on Windows also `STATUS_CONTROL_C_EXIT`), stops the comparison: no second run, no result, the temp files are removed.

### 8.3 Faithful mode with git-next

- **Why.** Env simulation cannot reproduce code-gated removals (R1–R6 in research §2). It also disappears when harnesses scrub env (`env -i`, `subprocess(env=…)`, Bazel, Nix).
- **How.**
  - `docker/git-next/Dockerfile` builds an upstream tag with `make WITH_BREAKING_CHANGES=YesPlease` (Rust enabled; Debian trixie toolchain) into `/opt/git-next`.
  - It is published as `ghcr.io/<owner>/git-next:<tag>` plus a Linux x86_64 tarball.
  - The tarball is `/opt/git-next` of the image, with the source of that Git next to it. The workflow builds both on every run; the release job is started by hand (2026-12-23: never run). The Action uses the image (§9), which exists.
  - `simulate --git /opt/git-next/bin/git` puts it first on `PATH` and injects nothing, because the 3.0 defaults are compiled in.
  - The file must be named `git`. `GIT_EXEC_PATH` is removed: it belongs to the other Git. `--only` and `--without` do not apply.
  - The tool checks the four defaults and one removal (`git whatchanged`) in a scratch repo, lists what it found and warns when something is missing; the command still runs.
- **Coverage check (v0.3 stretch).** An optional `--shim-log` places a `git` shim first on `PATH`: the tool binary dispatching on `argv[0]`, a real executable so Windows `CreateProcess` finds it. It logs argv, cwd and exit status of every git call, then reports "N git invocations, M `git init` under 3.0 defaults, K failures".
- **Licensing.** The git-next image is GPLv2. It is a separate artifact with its build recipe and upstream source reference (T14).

---

## 9. GitHub Action and distribution

```mermaid
sequenceDiagram
  participant W as Workflow (user repo)
  participant A as action.yml (composite, shell: bash on all OSes)
  participant R as GitHub Releases
  participant S as git3-audit
  participant C as codeql-action/upload-sarif@v4 (pinned SHA)
  W->>A: uses: owner/git3-audit@v1 (inputs: path, fail-on, sarif, baseline, …)
  A->>R: download archive for RUNNER_OS/ARCH + .sha256
  A->>A: verify sha256 + gh attestation verify (repo, workflow, tag)
  A->>A: unpack, check --version
  A->>S: scan … --report github --report sarif=$RUNNER_TEMP/g3.sarif
  S-->>A: exit code (held until upload finishes)
  opt sarif: true (needs security-events: write; public repo or Code Security licence)
    A->>C: sarif_file, category: git3-audit
  end
  A-->>W: annotations + step summary; exit per fail-on
```

- **Action rules:**
  - minimal permissions documented (`contents: read`, plus `security-events: write` only if SARIF);
  - internal actions pinned by SHA;
  - `simulate` refused under `pull_request_target`, `workflow_run` and `issue_comment` (T10);
  - inputs are never interpolated into shell `${{ }}`; they are passed via `env:`;
  - fail closed: no input skips the verification; without a verified binary there is no scan;
  - the scan step gets no token.
- **Action notes (2026-12-23):**
  - The scripts are in `action/`, tested by `action/test.sh` (offline, `gh` is a stub) and [action.yml](../.github/workflows/action.yml).
  - The checksum comes from the same place as the archive, so it finds only damage. The attestation is what proves the origin: `--repo`, `--signer-workflow` (`release.yml`), `--source-ref refs/tags/v<version>` (no older or other build under this version) and `--deny-self-hosted-runners`.
  - The default version is the one in the action's own `Cargo.toml`: pinning the action by SHA pins the tool. `latest` would undo the pin. A commit between two releases that already has the next version finds no release and fails.
  - Linux x64 uses the static musl build, which also runs in Alpine and old containers.
  - There is no free-form `args` input: splitting it into words is a way in for injected options.
  - `config-from-base` (T9) reads config and baseline of the base commit through the API, because a checkout often has one commit only. A missing file means no config (`--no-config`), never the one of the pull request.
  - Findings do not fail the scan step; a last step does, after the SARIF upload. Exit codes 2 and 3 fail at once and upload nothing.
- **`simulate` in the Action (2026-12-23):**
  - Order: scan, SARIF upload, simulation, result. The last step reports findings and a failed simulation separately; either fails the job.
  - The three refused events run with the secrets and the write token of the base repository, and workflows often check out the pull request there. The check is in the first step, before any download, and needs no list of "safe" repositories. An unknown event is refused too.
  - The input is a script (`bash -eo pipefail`, from a file), not a list of words: no splitting rules of our own. Bash is named by its path, because the first `bash` on a Windows `PATH` can be WSL.
  - The step has no token. `simulate.sh` also removes `GITHUB_TOKEN`, `GH_TOKEN`, their Enterprise names and the OIDC and runtime tokens that the workflow or runner put into the environment, and replaces `GITHUB_ENV`, `GITHUB_PATH`, `GITHUB_OUTPUT`, `GITHUB_STATE` and `GITHUB_STEP_SUMMARY` by scratch files. This is no sandbox: the command has the rights of the runner's user and can read a token that `actions/checkout` left on disk.
  - A first run with `true` as the command separates errors of the tool from exit statuses of the command and gives the notes for the summary. The summary has the command in a `<pre>` block with `&`, `<` and `>` escaped.
  - `simulate-compare`: 1 and 2 fail the job (2 answers nothing), 0 and 3 pass.
  - `simulate-git: git-next` copies `/opt/git-next` out of the image, named by digest in `action/lib.sh`; nothing in the image is run. Git has the path compiled in, so it goes to the same place, with `sudo -n` if needed. An existing `/opt/git-next` is used only when it is identical, and never overwritten.
- **Release pipeline:**
  - cargo-dist 0.34 targets: `x86_64/aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `x86_64/aarch64-apple-darwin`, `x86_64-pc-windows-msvc`;
  - shell and PowerShell installers, sha256 files;
  - **artifact attestations** (dist's built-in option, `actions/attest` v4, in the tag-only host job, so installers and checksums are covered too);
  - immutable releases; crates.io publish; `cargo binstall` metadata;
  - optional `ghcr.io/<owner>/git3-audit` (static musl, `FROM scratch`).
- **pre-commit:** `.pre-commit-hooks.yaml` (`language: rust`, `entry: git3-audit scan`, `pass_filenames: false`; `git3-audit-system` for an installed binary). The first design passed the file names. A whole scan is fast, agrees with CI and sees files that a change breaks indirectly; file names on the command line can be read as options (a file called `--no-config`), and pre-commit splits long lists over several runs.
- **GitLab:** a job in the README that downloads a release and produces a `codequality` artifact, also when the scan fails. No `include:` template yet: it would need a versioned place to include it from.

---

## 10. Verification architecture (V15): how "no mistakes" is enforced

| Layer | What | When | Blocks release? |
|---|---|---|---|
| Unit | parsers, `SpanMap`, `LineIndex`, path normalisation, global-option table, version table | every push | yes |
| Rule examples | generated test over `RULES`: positives fire at the annotated spans, negatives are silent | every push | yes |
| Snapshots | fixtures × {human, json, sarif, github, gitlab} with insta. Fixtures cover CRLF, BOM, lossy UTF-8, huge lines, `${{ }}`, pwsh steps, Dockerfile heredocs | every push | yes |
| Schema | JSON v1 schema; SARIF 2.1.0 official schema plus GitHub field limits | every push | yes |
| Property | `SpanMap` round-trip; fingerprints stable under unrelated line insertion; sort determinism | every push | yes |
| Fuzz | cargo-fuzz: sh_ast walker, lex_fallback, YAML extractor, Dockerfile, gitconfig, pwsh | nightly (5 min/target); ≥ 24 h cumulative before v1.0 | panics: yes |
| **Premises** | `premises/G3xyy.sh` asserts the breaking behaviour on **git-next** (e.g. `.git/HEAD` = stub, init+fetch mismatch, whatchanged absent) | every push + every new upstream rc | **yes** |
| **Fix verification** | each fix replacement succeeds on **git-min** (2.25) and **git-next** | every push | **yes** |
| **Drift watch** | weekly: BreakingChanges.adoc (`master`, `seen`) + `WITH_BREAKING_CHANGES` call sites vs pinned snapshot → issue on change | scheduled | triage |
| Upstream tags | new `v2.99*` / `v3*` tag → rebuild git-next → premises | scheduled | yes (for next release) |
| Corpus | pinned list of ~50 repos at fixed SHAs; diff of findings; labelled precision dashboard | weekly | precision targets for v1.0 |
| Platforms | full suite on Linux, macOS, Windows | every push | yes |

Premise script contract (bash, `set -eu`, isolated `HOME`, `GIT_CONFIG_NOSYSTEM=1`): it exits 0 if the premise holds for `$GIT`, 77 to skip. Runner modes `next` (real build), `sim` (3.0 defaults at system scope; code-gated premises skip) and `min` (fixes only); details in [premises/README.md](../premises/README.md). Example for G3103:

```sh
. "$(dirname "$0")/lib.sh"            # fresh_repo, commit, assert_eq …
fresh_repo r && commit r
assert_eq "$(cat r/.git/HEAD)" "ref: refs/heads/.invalid"     # file content is a stub
assert_eq "$("$GIT" -C r symbolic-ref --short HEAD)" "main"   # plumbing is right
```

---

## 11. Security controls (Part B mapping)

| Threat | Control (location) |
|---|---|
| T1 exec | no process spawning in `scan` (enforced by a test that runs scan with `PATH` empty); no git library linked |
| T2 fs tricks | `discover/` entry-type checks, size cap, no symlink follow |
| T3 exhaustion | caps in `source/`, `extract/` (YAML limits), `analyze/` (parse cancellation, region cap) |
| T4 ReDoS | `regex` only; `cargo-deny` bans `fancy-regex`, `pcre2` |
| T5 crash | per-file `catch_unwind`; fuzzing |
| T6/T7/T8 injection | `report/github.rs` escaping + stop-commands; `report/markdown.rs` escaping; `report/human.rs` control-char escaping (tests with hostile fixtures) |
| T9 suppression abuse | `--no-inline-ignores`, `--config`, unused-ignore report; Action input `config-from-base` |
| T10 simulate | docs (`--help`, README: trusted code only) + Action guard in `install.sh`: refused events; no tokens for the command (`simulate.sh`) |
| T11 supply chain | `cargo-deny` (advisories, licences, sources: crates.io only), Dependabot, attestations, SHA-pinned actions, signed tags, minimal deps |
| T12 corpus | safe tar extraction (reject abs, `..`, links, devices; byte and entry caps) in an isolated, secret-free job |
| T13 privacy | no network in scan; no telemetry |
| T14 licence | git-next separate, source-offer README |

---

## 12. Corpus pipeline (M5)

```text
xtask corpus select  → repos.csv (GitHub search: top-N stars per language + CI-heavy + random control; no forks/archived)
xtask corpus fetch   → tarball API @ pinned SHA → safe extract → ./corpus/<owner>/<repo>@<sha>/
xtask corpus scan    → lib::scan in-process → findings.jsonl (+ diagnostics, timings)
xtask corpus label   → interactive TUI/CSV: TP / FP / unsure + note (stratified sample, ≥30 per rule)
xtask corpus report  → DuckDB queries → tables/plots → report markdown + CSV dataset
```

- **Storage:** `repos(id, full_name, stars, lang, sha)`, `runs(id, tool_version, rules_snapshot)`, `findings(run_id, repo_id, code, severity, confidence, path, line, fp)`, `labels(fp, code, verdict, note)`.
- **Ethics:** public repos only; respect rate limits; publish aggregates plus links, never bulk code; outreach is manual, capped, and human-written (V17).

---

## 13. Architecture decision records (summary)

| ADR | Decision | Why | Consequence |
|---|---|---|---|
| 01 | Static scan never executes git or repo code | hostile-repo safety (repo config can run programs); determinism; speed | gitignore via `ignore` crate; no "tracked only" mode (use `--files-from` with CI-provided lists) |
| 02 | tree-sitter-bash for shell | precision (redirects, quoting, substitutions, multi-line) vs regex; error-tolerant | C grammar compiled by `cc`; MSRV 1.90; lexical fallback on ERROR nodes |
| 03 | Event-level YAML (`saphyr-parser`), no alias expansion | spans + bomb safety | anchors/`extends` analysed at definition site only |
| 04 | Hand-written Dockerfile, Makefile, gitconfig parsers | the formats are small; tree-sitter-dockerfile is stale | own fuzz targets |
| 05 | One package (lib + bin) + `xtask` | solo maintainer; one crates.io publish | lib API marked unstable until 1.0 |
| 06 | Rules are Rust code with static metadata; no DSL | logic-heavy rules (sequences, version-aware fixes); type safety | community rule packs deferred; registry test enforces completeness |
| 07 | Hand-rolled minimal SARIF structs + schema test | small, exact control over GitHub-specific fields | must track spec changes (rare) |
| 08 | Content-based blake3 fingerprints | stable across line moves and Rust versions | an edited line becomes a "new" finding (intended) |
| 09 | Premise and fix tests on real breaking-build Git are release-blocking | the plan changes; rule truth must be re-proven | needs the git-next image and nightly upstream tracking |
| 10 | Severity ⟂ confidence; default `min-confidence=medium` | adoption depends on precision | SARIF `precision` populated; noisy rules start as `note` |
| 11 | Version-aware fixes: flag form when `min_git` allows, else portable `-c key=value`; both ref-format names | unknown keys are ignored by old Git; env beats `-c`; 2.98 renamed keys | slightly verbose fix text; version table must stay correct (verified by fix tests) |
| 12 | Simulate injects 3.0 defaults at **system scope** (`GIT_CONFIG_SYSTEM` + include of the original file), both naming generations, with a self-check; faithful mode via git-next | env vars or `GIT_CONFIG_COUNT` override the scripts' own pins (tested); one name alone is a silent no-op (tested); code-gated removals need a real build | needs Git ≥ 2.32 (≥ 2.47 for faithful sha256/reftable, else marked approximate); ships a GPL container separately |
