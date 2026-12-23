# 03 — Revised plan

Today: **2026-12-08**. Git 2.98 final: late Dec 2026. Git **2.99 LTS + 3.0: April 2027** ([research §1](01-research.md#1-timeline)).
Name: **`git3-audit`** (D2, decided 2026-12-08). Earlier working name: `git3-ready`.

---

## 1. Goal and non-goals

**Goal:** before Git 3.0 ships, give teams a fast, *trustworthy* way to find and fix code that breaks under 3.0. That covers scripts, CI files, hooks, Dockerfiles, tests and config. Then publish evidence of how widespread the breakage is, and fix the worst cases upstream.

**Non-goals (v1):**

- auto-fixing files;
- analysing Git hosting servers;
- checking third-party library versions with definitive verdicts (advisory only, see V23);
- replacing Git's own deprecation warnings.

**Product principles**

1. **Precision over recall.** Every error-level finding must be true in ≥ 90% of cases (measured).
2. **Every claim verifiable.** Each rule cites its BreakingChanges item and has a premise test against a real `WITH_BREAKING_CHANGES` Git.
3. **Every finding explains itself.** It says what breaks, why, a fix that works on *your* minimum Git version, and how to silence it.
4. **Never executes the scanned code.** Static mode is offline and side-effect free.

---

## 2. Strategy and positioning (answers V1, V2)

### D1 — Build our own tool, or contribute to `git3ready`?

| Option | Pros | Cons |
|---|---|---|
| **A. Build, differentiated** (recommended) | Full ownership (CV); can fix precision at the root (AST, facts); verification architecture is a real moat; competitor has 0 users so the market is open | Two tools in a niche; must clearly beat on quality |
| B. Contribute to git3ready | No duplication; faster impact | Little ownership; regex architecture limits precision; maintainer responsiveness unknown (Dependabot PRs unmerged) |
| C. Report + upstream fixes only (use any scanner) | Highest visibility per hour | Weaker engineering showcase |

**Decision (2026-12-08):** A, with C's deliverables built in (report + upstream fixes are milestones M5–M6). Reassess at the kill criteria in [02 Part C](02-red-team.md#kill--pivot-criteria).

### Differentiation (planned, measurable)

| Axis | git3ready (observed) | This project |
|---|---|---|
| Analysis | regex lines | tree-sitter-bash AST → `GitCall` / `FileAccess` facts; execution-unit sequencing |
| Verification | none visible | premise tests on a real `WITH_BREAKING_CHANGES` build, plus a drift watch |
| Highest-impact rules | — | init→fetch / init→push hash mismatch, pseudorefs, `.git/HEAD` stub |
| Fixes | static text | version-aware (`min_git_version`), portable `-c` variants |
| CI | JSON | SARIF, annotations, step summary, GitLab Code Quality, baseline, Action, pre-commit |
| Simulation | env only | system-scope defaults (the scripts' own pins still win; both naming generations; self-checked) **plus faithful mode** (real breaking-build Git) |
| Evidence | — | precision per rule on a labelled corpus; public readiness report |
| Distribution | `cargo install --git` | crates.io, prebuilt binaries (6 targets), Action, container |

### D2 — Name

Recommend renaming to avoid confusion with `git3ready`. Candidates checked 2026-12-08:

- **`git3-audit`** (recommended): free on crates.io, no GitHub repo by that name.
- `git3lint`: same availability.

**Decision (2026-12-08):** `git3-audit`. Re-checked that day: still free on crates.io, no GitHub repo by that name.

---

## 3. Release scope

| Release | Scope | Target |
|---|---|---|
| **v0.1.0** "scanner" | Discovery; classify; shell AST; YAML CI (GitHub Actions, GitLab, generic); Dockerfile; gitconfig; 20 rules (mostly high-confidence); human + JSON; inline/config suppression; `rules`, `explain`; prebuilt binaries + crates.io | **2027-01-08** (hard stop 01-15) |
| **v0.2.0** "CI-native" | SARIF 2.1.0 (schema-validated); `github` format (annotations + step summary + stop-commands); baseline; `--files-from`; pwsh lexer; Makefile extractor; 5 more rules (G3204–G3207, G3602) + G3801 advisory; **GitHub Action**; pre-commit hook | 2027-01-22 |
| **v0.3.0** "simulate" | `simulate -- CMD` (env + `GIT_CONFIG_COUNT`, both name generations, version gating, `--compare`, `--print-env`); **faithful mode** (git-next container/binary); GitLab Code Quality output | 2027-02-05 |
| **v0.4.0** "precision" | Fixes from corpus triage; precision numbers published per rule; perf tuning | 2027-03-05 |
| **Report** | Public readiness report + dataset + methodology | **2027-03-15** |
| **v1.0.0** | Stable JSON schema and rule IDs; re-verified against 2.99/3.0 rcs; ships on Git 3.0 GA day | April 2027 |

The rule catalog is in [05-rules.md](05-rules.md); the architecture is in [04-architecture.md](04-architecture.md).

---

## 4. Milestones

Effort is in focused person-days (pd). Assumes about full time. If part-time, apply the cut list (§6).

### M0 — Foundations · Dec 8–13 · 4 pd

- [x] **D1** decided: option A, build our own (2026-12-08).
- [x] **D2** decided: `git3-audit` (2026-12-08).
- [x] Create the repo on the owner's GitHub account: `git init`, licence **MIT OR Apache-2.0**. Done 2026-12-10; public since 2026-12-11.
- [x] Cargo package (lib + bin) + `xtask`.
- [x] CI on Linux/macOS/Windows: `fmt`, `clippy -D warnings`, `test`, `cargo-deny`, MSRV 1.90 job. Green 2026-12-11.
- [x] **Spike 1:** tree-sitter 0.27 + tree-sitter-bash 0.25. Parse a script, walk commands and redirects, map spans. Decide AST vs lexer by 12-11. **Done 2026-12-09: AST adopted, lexer fallback mandatory** ([spikes/01](spikes/01-tree-sitter-bash.md)).
- [x] **Spike 2:** `saphyr-parser` events. Exact spans for block, plain and quoted scalars; aliases not expanded. Fallback: tree-sitter-yaml. **Done 2026-12-10: saphyr adopted; spans re-derived and verified per scalar (332,690/332,690 in a 2,338-file corpus); line-based fallback for strict-YAML rejects** ([spikes/02](spikes/02-saphyr-yaml.md)).
- [x] **git-next image:** Debian + rustc/cargo. Build upstream `v2.98.0-rc1` with `WITH_BREAKING_CHANGES=YesPlease`. Publish to GHCR (`git-next:2.98.0-rc1`). **Done 2026-12-11** ([docker/git-next](../docker/git-next/)).
- [x] **Premise harness** (`xtask premise`): port [`research/premise-probe.sh`](../research/premise-probe.sh) into one premise per rule; run in CI inside git-next and on git-min (Git 2.25, the default `--min-git`). **Done 2026-12-10:** 19 premises + 1 n/a, 15 fix scripts; modes `next`/`sim`/`min`; CI jobs for sim, git-min and git-next (2026-12-11: 19/19 premises and 15/15 fixes pass on git-next) ([premises/README](../premises/README.md)).
- [x] Re-verify the actions/checkout failure on git-next. **Confirmed 2026-12-11** with the real action (v7.0.1).
- [ ] File [upstream/actions-checkout-issue.md](upstream/actions-checkout-issue.md) (owner).

**Exit:** CI green on 3 OSes; spikes decided; ≥ 5 premises passing on git-next.

### M1 — Scanner core · Dec 14–27 · 9 pd

- [x] `discover` (ignore walker, hidden on, `.git/` pruned, no symlinks, regular files only, size cap). Done 2026-12-16: plus `.git3-audit-ignore`, `--include-git-hooks` option, bare-repo tree facts (objects/ skipped). Parallel walk done 2026-12-18 (60k files: 4.5 s → 0.8 s). Open: NFC path normalisation.
- [x] `classify` (path + shebang). Done 2026-12-16: arch §6.2 table, `action.yml` needs `runs:`, Tcl `exec wish` trick excluded (spike 1).
- [x] `source` (bytes, BOM, CRLF-aware `LineIndex`, lossy decode flag). Done 2026-12-16: binary sniff, size cap re-checked after read, code-point columns.
- [x] `prefilter` (Aho-Corasick anchors). Done 2026-12-18: default anchor set until rules carry their own; 75% of a 41k-file crate corpus skips extraction.
- [x] `engine` (rayon, per-file `catch_unwind`, deterministic sort). Done 2026-12-18: panics become `internal` diagnostics; diagnostics to stderr. 60k-file tree (Windows, warm cache, 16 threads): ~4 s.
- [x] `extract`: shell, GitHub Actions/GitLab/generic YAML, Dockerfile, gitconfig → regions with span maps; execution units. Done 2026-12-18: Spike 2 mapper ported with per-scalar verify (`approx` on mismatch); GHA shell resolution (step → job → workflow → runner OS); GitLab default/job scripts, `!reference` skipped; line-based fallback for YAML saphyr rejects (`yaml-parse` diagnostic); Dockerfile stages, continuations, BuildKit flags, exec form, heredocs, `SHELL`, `# escape=`; gitconfig `!` aliases.
- [x] `analyze`: tree-sitter → `GitCall`, `CommandCall`, `FileAccess`, `UnitEvents`; git-dir path normalisation. Done 2026-12-18: Spike 1 walker (single cursor, per-line degradation, lexer for error lines and cancelled parses, nested `sh -c`/`eval`/heredoc via included ranges, 2 s budget); prefix unwrapping and git(1) global arity; file-access table; events with pins (both ref-format name generations), cwd per subshell scope, `git -C`, shell sessions per region. pwsh/cmd lexed only (degraded) until M3; code-language literals with rules batch A. R3 metric: 0/231 parse-degraded git calls on this repo, 1/99 on the crates.io corpus.
- [x] Outputs: human (annotate-snippets) + JSON v1. Inline directives + `.git3-audit.toml` (deny unknown keys). Exit codes. Done 2026-12-19: rule API (`Rule`, `RuleMeta`, `Hit`, `Sink`) and `Finding`; hits placed via span maps, confidence −1 per degraded/approx/lossy, fix picked by `min_git`; `[rules]` off/severity, `[[ignore]]` globs, `--config`/`--no-config` (T9), `--no-inline-ignores`; `ignore[…]`/`ignore-file[…]` directives (marker must start a comment); blake3 fingerprints (ADR-08); `--report human|json[=file]`, `--fail-on`, `--min-confidence`, `--min-git`; `docs/schema/report-v1.json` checked in tests; insta snapshots. Later: `--deny-blanket-ignores`, unused-ignore report, baseline (all done in M3).
- [x] **Rules batch A** (literal/structural): G3401–G3407, G3101–G3105. Done 2026-12-21: 12 rules, each with ≥ 3 firing and ≥ 3 silent examples run by one test that also checks the premise script exists; the fix shown follows the kind of access (read, existence, list, delete); settings read from gitconfig files, `git config`, `-c` and `GIT_CONFIG_KEY_n`. Source code analysed by a string/bracket tokenizer: list-form argv, command strings given to exec-like calls, file APIs and path joins. Zero findings on Git's own installed scripts. Open: `GIT_GRAFT_FILE` in YAML `env:` and Dockerfile `ENV`; commands built over several statements.

**Exit:** fixture snapshots stable; scan of a 10k-file repo < 1 s on 8 cores.

### M2 — Rules complete → v0.1.0 · Dec 28 – Jan 8 · 8 pd

- [x] **Rules batch B** (sequence/semantic): G3201–G3203, G3301, G3601, G3701, G3702, G3501.
  - [x] G3201–G3203. Done 2026-12-22: literal rules over string and regex literals in code and over text outside `#` comments elsewhere (shell, YAML, Dockerfile, gitconfig); a `{40}` next to a 64-digit form stays silent; G3203 is an error in hooks, CI and shell, a warning elsewhere. Open: comments are found line by line, so quotes that span lines can hide or expose a `#`.
    - 2026-12-22: in shell (scripts, `run:` steps, `RUN`, recipes, `!` aliases), G3201/G3202 read only the arguments of `grep`/`egrep`/`sed`/`awk`/`perl` (past `sudo`/`command`/…) and the right side of `[[ =~ ]]`, using `CommandCall` facts; `echo '[0-9a-f]{40}'` is silent. A 64-digit form in any argument of the same command keeps it silent. G3203 still reads all shell text outside comments: its IDs are values compared with `[`, `case` and `git` arguments, and the spec makes it an error in hooks and shell. PowerShell `Select-String`, `-match` and similar are read since 2026-12-23. Open: cmd `findstr` is not read.
  - [x] G3301, G3601. Done 2026-12-22: sequence rules over unit events. Every git call is now an event (plain ones as `Event::Git`) linked to its `GitCall`. G3301 matches each event to the latest repo created in the unit that holds its dir (an unknown dir is maybe-same, confidence medium); fires on revision and branch arguments (`log`, `rev-parse`, `diff`, …, `checkout`/`switch` unless fetched first, `branch -u`) and on pushes whose source is local `master`, with the init as related location; `checkout -b`, `branch -m`, `symbolic-ref`/`update-ref` or a push of `master` into the repo make `master` legitimate anywhere in the unit. Variant (c): a clone of a bare unpinned repo that got only non-`main` pushes (medium). G3601 fires on discovering git calls whose dir is (or is inside) a bare repo created in the unit (high) or whose last component ends in `.git` (medium); silent for `--git-dir`, `GIT_DIR` (prefix or export), `--bare`, `-c`/global `safe.bareRepository=all`, `init`/`clone`/`version`/`ls-remote <url>`/`config --global`, and hook files. Premises and fixes pass in sim (Git 2.55). Open: branch names reached through variables; `cd` into a subdir of a name-only `*.git` dir.
  - [x] G3701, G3702, G3501. Done 2026-12-22; batch B complete. G3701/G3702: one finding per unpinned `git init` (the clearest fetch or push), remotes resolved through `remote add`, `set-url` and `config remote.*.url`; high for URLs and URL-named variables, medium for other remotes, unknown dirs and code. A pin in YAML `env:` or Dockerfile `ENV` silences the whole file. G3501 (premise n/a): source, build and no mention of Rust in the stage, its base stages or the file; version from the archive name, `--branch`, `checkout`, `ARG`/`ENV`; error from 2.55 or unknown, warning below or with `NO_RUST`. Premises pass in sim (Git 2.55); G3701's fix script skips below 2.98 at its `ls-remote --show-object-format` step. Open: G3501 does not follow source copied between stages (`COPY --from`) or a download URL held in a variable.
- [x] Each rule: ≥ 3 positive + ≥ 3 negative examples; a premise (or a justified `n/a`); a docs page generated from metadata. Done 2026-12-22: all 20 rules pass one test that also needs an explanation, a reason and `.na` file for an n/a premise, and fix floors that match the feature table. `cargo xtask docs-gen` writes [rules/](rules/README.md); a test fails when a page is stale, missing or extra (`--check` does the same by hand).
- [x] `rules`, `explain`; `--min-git`; coverage footer. Done 2026-12-22: `explain` takes a code or name and prints the docs page; an unknown rule exits 2. Text reports now name the other fixes. The footer adds rules turned off, files not fully parsed, crashed files, Makefiles (recipes not read until M3) and a "0 findings does not mean ready" line; JSON gains `rules_off` and `partly_parsed`. Files such as `dockerfile.rs` are now source code, not Dockerfiles. Open: the footer names `simulate` only once it exists (M4); a Dockerfile called `Dockerfile.go` is read as Go.
- [ ] cargo-dist release (6 targets): x86_64/aarch64 Linux gnu, x86_64 Linux musl, x86_64/aarch64 macOS, x86_64 Windows. Attestations + checksums. crates.io publish.
  - 2026-12-22: setup ready, nothing released. `dist-workspace.toml` (cargo-dist 0.34.0) generates `release.yml`: a version tag builds the 6 targets, shell and PowerShell installers and sha256 files, attests them all and creates the GitHub release; pull requests build everything but attest and release nothing. Actions pinned by SHA, no build cache. Version set to 0.1.0; the crate holds the source, tests and the docs and premises its tests read, and `cargo publish --dry-run` passes. Tested on Windows: `dist plan`, local archive, its binary, the PowerShell installer against a local server. Only CI can prove: the other 5 targets, attestations, the release itself. `cargo binstall` and the shell installer need a real release. Open: the workflow installs cargo-dist by version, not by hash; crates.io publish is manual (trusted publishing needs the crate to exist first).
- [x] Dogfood on 20 diverse repos (including git.git and this repo). Fix false positives. Done 2026-12-22: 20 public repos plus this one, every error read in its source; errors 133 → 77, none a known false positive. Self-scan: 0 findings, 66 suppressed with reasons in `.git3-audit.toml`. Speed: 14,183 scanned files in 0.70 s on 8 logical processors once the files were read before; the first read of a fresh clone is far slower on the Windows test machine (72.7 s for 32,116 files with no analysis at all). Open: speed on Linux and CI runners. Details and limits: [dogfood.md](dogfood.md).

**Exit:** v0.1.0 tagged; README quick-start; no known false positives on the dogfood set for error-level rules.

### M3 — CI-native → v0.2.0 · Jan 11–22 · 8 pd

- [x] SARIF writer + schema test (vendored `sarif-schema-2.1.0.json`) + GitHub limits guard. Done 2026-12-22: `--report sarif[=file]`, `--sarif-category`, `--sarif-suppressed`; rule help and docs links, code-point columns, linked related locations, fingerprints, URIs from the repository root also for a scanned subfolder. Every firing rule example is checked against the official schema by our own draft 4 validator (an unknown keyword fails the test); the reports of this repo, git, git-lfs, git-plugin and libgit2 also pass Python's `jsonschema`. The guard drops the least severe results above 25,000 results or 10 MB gzip and says so in the file and on stderr. Open: no real upload to GitHub yet (comes with the Action); uploads through the REST API lack GitHub's own fingerprint (`primaryLocationLineHash`).
- [x] `github` reporter: top-N annotations, step summary, stop-commands, escaping. Done 2026-12-23: `--report github` prints the text report between `stop-commands` markers, then up to 10 annotations per level (most severe first) and a line with the number left out, and appends a table to `$GITHUB_STEP_SUMMARY` within 1 MiB. The other reports and stderr cannot run a workflow command either. Tests use 24 hostile names and contents against a model of the runner's command reader and a Markdown parser. Also: a failed report write says "cannot write"; G3601 names the current directory instead of an empty path; the SARIF tests take about 7 s instead of 30 s. Open: not run in a real workflow yet (comes with the Action).
- [x] `baseline` subcommand + `--baseline`; `--report-unused-ignores`; `--files-from -`. Done 2026-12-23: `git3-audit baseline [-o FILE]` writes path, rule and fingerprint, one line per finding ([schema](schema/baseline-v1.json)), and overwrites only a baseline; `scan --baseline FILE` hides these in all four reports and for the exit code, and counts entries that no longer match. `--files-from FILE|-` narrows the walk to a list (newline or NUL, Git's quoting, Windows paths, UTF-16), so a listed path cannot leave the scan root. `--report-unused-ignores` checks directives and `[[ignore]]` entries down to the single ID and path; `--deny-blanket-ignores` exits 1. JSON gains `suppressed.baseline`, `baseline`, `unused_ignores`, `denied_ignores` and a `level` per diagnostic. This repo has no unused ignore. Open: a finding in an unlisted file that a listed one causes (a sourced script) is not seen; strings outside source code (heredocs) can look like a directive to the two ignore checks.
- [x] pwsh lexer for `GitCall` + paths; Makefile recipe extractor. Done 2026-12-23: a hand-written PowerShell reader for `.ps1` files and `pwsh`/`powershell` steps, and a Makefile extractor that applies what `make` does to a recipe and keeps positions exact ([architecture §6.2 and §6.3](04-architecture.md)). Rules, ignore comments, `--report-unused-ignores` and fingerprints work on both. The reader was compared with PowerShell's own parser on 1,502 files: 66,584 commands, 85 not found, none of them a Git call. Rescan of 32 public repositories: 5 new errors, all read, no known false positive; 6 new warnings; nothing lost (details in [dogfood.md](dogfood.md)). Open: a make variable that holds a URL or a path is not looked up; `cmd` and `bat` files are still only searched for Git calls.
- [x] Medium rules (off or `note` by default until corpus precision is known): G3204–G3207, G3602; advisory G3801 (off by default). Done 2026-12-23: every rule has a default state (`on`, `note`, `off`) that `rules`, `explain`, the docs pages and the coverage footer show and `[rules]` changes (`G3204 = "on"`); off and note work the same in all four reports, baselines and `--report-unused-ignores`. G3204–G3207 and G3801 are off, G3602 is a note. They read source code, shell, PowerShell, Makefiles and, for columns, SQL in strings and scripts. Precision on 32 public repositories at the default confidence: G3204 9 of 9 right, G3206 3 of 3, G3207 1 of 1, G3205 no hit, G3602 35 and G3801 183 findings, all right in the samples read (details in [dogfood.md](dogfood.md)); defaults stay as planned. A default scan gains only G3602 notes. Premises and fixes pass in sim mode. Open: too few hits of G3205–G3207 to change a default (M5 corpus); the new premises have not run on git-next or Git 2.25 yet; G3801 needs the first fixed `actions/checkout` release in its table once there is one.
- [ ] **Action** (composite): download → verify checksum + `gh attestation verify` → scan → `codeql-action/upload-sarif@v4` (optional) → summary. Self-test matrix on 3 OSes.
  - 2026-12-23: written and tested locally, not yet run on GitHub. `action.yml` with scripts in `action/`: checksum, then attestation bound to repository, release workflow and version tag; no input skips them, nothing is unpacked before both pass. Inputs for the scan options, SARIF upload, `config-from-base` (T9) and `binary`. `action/test.sh` (offline fixture release, `gh` as a stub) passes on Windows and Linux: 124 checks, among them a changed archive, broken or missing checksum files, a failed attestation, hostile versions and paths. The real `gh` refuses the fixture. `actionlint` and `shellcheck` are clean. Self-test workflow `action.yml`: 3 OSes, this repository with SARIF upload, pre-commit.
  - Only CI can prove: `action.yml` itself (steps, outputs, `if` conditions), macOS, the SARIF upload, `config-from-base` against the real API. Only a release can prove: the download from GitHub and an attestation that passes (job `released`, started by hand). The `simulate` input came with M4.
- [x] `.pre-commit-hooks.yaml`. Done 2026-12-23: `git3-audit` (builds from source) and `git3-audit-system` (installed binary). Both scan the whole repository (`pass_filenames: false`, reasons in [architecture §9](04-architecture.md)); no change to the CLI needed. Tested with pre-commit 4.6.2 on Windows: `try-repo` on a clean repository and one with an error, and a config with `rev` and `--baseline`. Open: `rev: v0.1.0` needs the release; pre-commit builds without `--locked`.

### M4 — Simulate → v0.3.0 · Jan 25 – Feb 5 · 7 pd

- [x] `simulate -- CMD`: env builder (3.0 defaults in a system-scope file via `GIT_CONFIG_SYSTEM` that includes the original system config; both name generations; env fallback marked approximate); self-check per aspect; `--only/--without`; `--compare` (baseline run vs 3.0 run); `--print-env sh|pwsh|github`.
  - 2026-12-23: the core is done: env builder, self-check, `--only`/`--without` and the runner ([architecture §8](04-architecture.md)). The self-check also names settings that hide a default. Under `GIT_CONFIG_NOSYSTEM` only `sha256` and `reftable` have a fallback. The footer of `scan` names `simulate`. Tested on Windows (Git 2.55), Ubuntu in WSL (2.53) and in containers with 2.34, 2.47 and git-next 2.98.0-rc1. Open: not run on macOS.
  - 2026-12-23: `--compare` and `--print-env` are done ([architecture §8.1 and §8.2](04-architecture.md)). `--compare` has its own exit statuses (0 to 3), says when both runs had the same defaults and does not blame Git 3.0 when the command fails today. The output of `--print-env` is tested in real `sh` and PowerShell with a temporary directory whose name contains quotes, `$(…)` and non-ASCII characters. Ctrl-C on Windows is tested now, with one and with two runs. The checks run in parallel. Open: `--print-env github` was not run in a real job.
- [x] Exit-code conventions 125/126/127. Done 2026-12-23: also for wrong options (125), signals (128 + number) and 32-bit statuses on Windows.
- [ ] Faithful mode: `--git <path>`; Action input `simulate:` using the git-next image or tarball.
  - 2026-12-23: `--git` done and run with git-next 2.98.0-rc1; it warns when the Git lacks the 3.0 defaults or removals. Open: the Action input.
  - 2026-12-23: the Action has `simulate`, `simulate-only`, `simulate-without`, `simulate-compare` and `simulate-git` ([architecture §9](04-architecture.md)). It refuses `pull_request_target`, `workflow_run` and `issue_comment`, gives the command no token and reports its failure apart from findings. `simulate-git: git-next` uses the published image by digest. `action/test.sh` passes on Windows and Linux (276 and 282 checks; on Linux also with the real git-next from the published layer and with bash 3.2, the version of macOS). `git-next.yml` packs a tarball with its source.
  - Only CI can prove: the steps in a real job, macOS, `docker` and `sudo` on the runner, the tarball built there. The self-test covers these. Only the owner can start: the tarball release and its attestation. git-next exists only for Linux x64.
- [x] GitLab Code Quality reporter (check which GitLab tier displays it before advertising).
  - 2026-12-23: `--report gitlab[=file]` is done, with a job for `.gitlab-ci.yml` in the README ([architecture §7](04-architecture.md)). Tiers: merge request reports in Free, the pipeline tab from Premium, the Changes view only in Ultimate. Open: not uploaded to a real GitLab project; the README job needs the v0.1.0 release.

### M5 — Corpus and precision → v0.4.0 · Feb 8 – Mar 5 · 12 pd

- [ ] Select 300–500 repos: top-starred per ecosystem, CI-heavy repos, plus a random control sample. Exclude forks and archived repos.
- [ ] Fetch via GitHub **tarball API** (no git execution) with safe extraction (T12); pin commit SHAs.
- [ ] Scan with the library directly (`xtask corpus`) → JSONL/SQLite → DuckDB analysis.
- [ ] Label a stratified sample: ≥ 30 findings per rule, or all if fewer. Compute precision. Fix or demote rules below target.
- [ ] Upstream: human-written issues/PRs for high-impact findings. **≤ 10 per week**, follow each CONTRIBUTING, one per repo, track outcomes.

### M6 — Readiness report · Mar 8–15 · 4 pd

- [ ] Report: % repos affected (by rule, ecosystem, CI system); top patterns with real (linked) examples; methodology; limitations; precision table.
- [ ] Publish blog + dataset (CSV) + scripts.
- [ ] Announce: Git Rev News submission, r/git, Lobsters, HN; optionally a short note to the Git list.

### M7 — Release window → v1.0.0 · Mar 16 – May 2 · ~1 pd/week

- [ ] Each 2.99/3.0 rc: rebuild git-next; premises run automatically; update rules.
- [ ] Watchlist W1 (lowercase OIDs) if merged.
- [ ] v1.0.0 on 3.0 GA (stable JSON schema v1, frozen rule IDs). Post-release triage; report addendum after 4 weeks.

---

## 5. Definition of done: one rule

1. `RuleMeta` complete: code, slug, title, category, BreakingChanges anchor, `status`, severity, confidence, languages.
2. ≥ 3 firing and ≥ 3 non-firing examples, executed by the generic rule test.
3. Premise script passes on git-next (or `premise = n/a` with a reason, e.g. a pattern-hygiene rule).
4. Every fix variant is tagged with `min_git`. Fix-verification script passes on old Git **and** git-next.
5. Message has four parts: what breaks, why, a fix valid for the user's `min_git`, and how to silence (ID).
6. Generated docs page; entry in CHANGELOG.

---

## 6. Cut list and must-not-cut

**Cut first, in this order:**

1. GitLab Code Quality output
2. `--compare` in simulate
3. Makefile extractor
4. pwsh lexer (keep a regex fallback)
5. Medium rules G3204–G3207
6. Homebrew tap and tool container

**Never cut:**

- premise tests;
- precision measurement;
- G3701/G3702 (the headline breakages);
- SARIF + Action (the differentiator);
- the report date.

---

## 7. Success metrics

| Area | Metric | Target |
|---|---|---|
| Quality | Precision on labelled corpus | ≥ 90% (high-confidence), ≥ 70% (medium) |
| Quality | Fuzzing | 0 panics across cumulative ≥ 24 h per parser |
| Quality | Premises | 100% of enabled rules pass on the latest git-next |
| Speed | 10k-file repo / 100k-file monorepo | < 1 s / < 10 s on 8 cores |
| Delivery | v0.1 / report | ≤ 2027-01-15 / 2027-03-15 |
| Impact | Upstream fixes accepted | ≥ 5 by 2027-04-30 |
| Impact | Public repos using the Action (code search) | ≥ 25 by 2027-05-31 |

---

## 8. Decision log

| ID | Decision | Status |
|---|---|---|
| D1 | Build our own, differentiated (option A) | **decided 2026-12-08** |
| D2 | Name: `git3-audit` | **decided 2026-12-08** |
| D3 | Licence MIT OR Apache-2.0 | proposed |
| D4 | tree-sitter-bash for shell; hand parsers for Dockerfile/Makefile/gitconfig; `saphyr-parser` events for YAML | shell **decided 2026-12-09** ([Spike 1](spikes/01-tree-sitter-bash.md)); YAML **decided 2026-12-10** ([Spike 2](spikes/02-saphyr-yaml.md)) |
| D5 | Static scan never runs git or any repo code | decided (security) |
| D6 | Rule IDs `G3xyy` + slug; never reused | proposed |
| D7 | One package (lib + bin) + `xtask`; no rule DSL in v1 | proposed |
| D8 | Ecosystem rules are data-driven, advisory, carry `verified_on` | proposed |
| D9 | MSRV 1.90; tier-1 targets: Linux gnu/musl, macOS, Windows MSVC | proposed |

---

## 9. Next actions (this week)

1. D1 (option A) and D2 (`git3-audit`) are decided (2026-12-08).
2. **Owner:** create the GitHub repo `git3-audit`; then scaffold the Cargo project and CI in `D:\git3`.
3. Spikes 1–2 and the git-next image, then the premise harness.
4. Verify actions/checkout on git-next, then file the upstream issue (draft ready).

---

## 10. Launch plan (visibility and adoption)

**Principle:** people star a tool that fixes their real problem in seconds. Attention peaks around Git 3.0 (April 2027), so the job is to be the obvious answer when people search for "is my repo ready?". Announcements follow the milestones in §4.

### Before launch (M0–M2, Dec 2026 – Jan 8)

- [ ] Repo: clear description; topics `git`, `git-3`, `sha256`, `reftable`, `linter`, `ci`, `github-actions`, `rust`; social preview image.
- [ ] README first screen: one-line pitch, a copy-paste install, a demo GIF of a real scan, and one real finding (init then fetch fails under 3.0).
- [ ] crates.io publish and prebuilt binaries (`cargo install git3-audit` works).
- [ ] Blog post: "`git init` + `git fetch` breaks under Git 3.0" (explains G3701/G3702).

### Wave 1: v0.1 (~2027-01-08): feedback, not stars

- [ ] Short posts on r/rust and r/git; submit to This Week in Rust.
- [ ] Ask for false-positive reports and fix them fast.

### Wave 2: v0.2 (~2027-01-22): CI-native

- [ ] Publish the Action to GitHub Marketplace.
- [ ] Post on r/devops, with a screenshot of the Action annotating a PR.
- [ ] File the actions/checkout issue once it has been verified on git-next.
- [ ] Offer a "checked by git3-audit" README badge.

### Wave 3: readiness report (2027-03-15): the main launch

- [ ] Publish the report: "X% of N popular repos break under Git 3.0", plus dataset and method.
- [ ] Same day: Show HN (title states the problem, not the tool), r/programming, Lobsters, Git Rev News, social posts.
- [ ] Upstream fixes to affected projects: human-written, ≤ 10 per week, following each project's CONTRIBUTING; mention the tool in the PR description.

### Wave 4: Git 3.0 release week (April 2027)

- [ ] Post "Git 3.0 is out: check your repo in 10 seconds".
- [ ] v1.0.0 release.
- [ ] Follow-up post: "What broke in week one" (from issues and corpus).

### Ongoing

- Answer issues within 48 h. Label `good first issue`.
- Release notes for every version.
- Track stars, downloads and Action users weekly.

### Rules

- No bought stars, star-for-star swaps or link spam (against GitHub's rules; damages trust).
- Claim only measured results (precision numbers from §7). One noisy rule can sink an HN thread.
- One channel at a time; don't post the same link everywhere on one day.

### Targets

| By | Stars | Other |
|---|---|---|
| 2027-03-14 (before report) | ≥ 100 | ≥ 5 external issues or PRs |
| 2027-03-31 (after report) | 500–2,000 | report front page on HN or r/programming |
| 2027-05-31 | — | ≥ 25 public repos using the Action (as in §7) |
