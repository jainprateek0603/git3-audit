# 02 — Red team: weaknesses in the plan, threat model, risk register

This document has four parts:

- **Part A** attacks the original pitch.
- **Part B** is the security threat model of the tool itself.
- **Part C** attacks the revised plan (second-order risks).
- **Part D** lists what a second, source-level verification pass corrected.

Every item maps to a fix in [03-plan.md](03-plan.md) or [04-architecture.md](04-architecture.md). Severity: 🔴 fatal if ignored · 🟠 major · 🟡 minor.

---

## Part A — Weaknesses in the original pitch

| ID | Weakness | Sev | Evidence | Fix (where) |
|---|---|---|---|---|
| V1 | "No scanner was found" is false. **git3ready** (Rust, same scope) has existed since 2026-09-23 | 🔴 | research §6 | Reposition around precision, verification, CI-native output, the report and upstream fixes; decision D1 (plan §2) |
| V2 | Name `git3-ready` collides with `git3ready` | 🟠 | research §6 | Rename (D2). `git3-audit` is free on crates.io and has no same-named GitHub repo |
| V3 | Timeline is vague ("spring 2027"). 2.99 LTS + 3.0 are due **April 2027**, and 2.98 ships this month | 🟠 | research §1 | Dated milestones; v0.1 by 2027-01-08; report by 2027-03-15 (plan §3–§4) |
| V4 | Window framed as "peaks at release". Adoption lags (distros, runner images, Homebrew vs Debian), so value runs **through 2027**. But attention peaks Mar–May | 🟡 | release model | Post-release phase M7; rule packs keyed by target version so the tool outlives 3.0 (arch §5.4) |
| V5 | Rule list incomplete: misses `$GIT_DIR/branches\|remotes`, `commentChar/commentString=auto`, `preferSymlinkRefs`, and proposed lowercase-only OIDs | 🟠 | research §2 | Rule catalog G3405–G3407; watchlist W1 (05-rules) |
| V6 | Misses the **biggest practical breakages**: `git init`+`fetch` and `git init`+`push` fail on hash mismatch against SHA-1 remotes (deploy scripts, CI "fetch one SHA" idiom, `actions/checkout`) | 🔴 | probe #5 | Rules G3701/G3702; upstream issue draft; headline of the report |
| V7 | Misses `.git/HEAD` stub content (`ref: refs/heads/.invalid`) and pseudoref files (`CHERRY_PICK_HEAD`, `ORIG_HEAD`, …) | 🟠 | research §4 | G3103–G3105, with `FETCH_HEAD`/`MERGE_HEAD` explicitly exempt |
| V8 | "Build images without Rust break at 3.0" is wrong: they break **now** (since 2.55) unless `NO_RUST` is set. 3.0 removes the opt-out | 🟠 | research C5 | G3501 is version-aware: pinned < 2.55 → warning; ≥ 2.55 or unpinned → error; `NO_RUST` → "opt-out removed in 3.0" |
| V9 | A naive `master` check floods users with false positives. Existing repos keep `master`; only **`git init`-created** repos change | 🔴 | C3 semantics | G3301 fires only on `master` use after an unpinned `git init` in the same execution unit (arch §6.3) |
| V10 | Regex-only scanning: false positives (comments, docs, YAML `name:` keys) and false negatives (multi-line commands, `git -C x -c k=v whatchanged`, quoting) | 🟠 | competitor is regex-only | tree-sitter-bash AST plus a structured `GitCall` model; regex kept only for literal-pattern rules (arch §6) |
| V11 | Dynamic mode via `init.defaultRefFormat` alone relies on a name that 2.98 deprecates; `init.defaultRefStorageFormat` alone does nothing on ≤ 2.97 (tested on 2.55) | 🟠 | research §3 | Set **both** names (arch §8.1) |
| V12 | Env/config simulation **cannot** emulate code-gated removals (whatchanged, `--stdin`, remotes dirs, comment `auto`, symlink refs). It is also lost when test harnesses scrub env (`env -i`, `subprocess(env=…)`, Bazel, Nix) | 🟠 | research §2 | "Faithful mode": a real `WITH_BREAKING_CHANGES` Git binary/container (arch §8.3) |
| V13 | SARIF code scanning is **free only for public repos**. Private repos need a GitHub Code Security licence | 🟠 | research §7 | Also emit annotations, a step summary, JSON and GitLab Code Quality (arch §7) |
| V14 | GitHub shows only the top 5,000 SARIF results and caps annotations (~10/type/step) | 🟡 | research §7 | Severity-sorted truncation with a notice; full detail in step summary and JSON; baseline for big repos |
| V15 | "Every rule ships with a test" tests **matching**, not **premises**. If Git changes course, tests stay green while advice goes wrong | 🔴 | living doc; P1 only in `seen` | Premise tests run against a real breaking build every CI run and every upstream rc; weekly drift watch on BreakingChanges.adoc (arch §10) |
| V16 | Fix suggestions can break older Git: `--object-format` needs 2.27, `-b` 2.28, `--annotate-stdin` 2.36, `--ref-format=reftable` 2.45, `init.defaultObjectFormat` 2.47, `ls-remote --show-object-format` and `--ref-storage-format` 2.98 | 🟠 | arch §6.5 (verified floors) | Version-aware fixes; `min_git_version` config; portable `-c key=value` variants (arch §6.5) |
| V17 | "Scan a few hundred repos, send fixes upstream" carries spam/ToS risk. Careless cloning of untrusted repos is a security risk too | 🟠 | — | Tarball API (no git execution), sandboxed, human-written PRs, ≤ 10 outreach/week (plan §4 M5) |
| V18 | Windows blind spots: CRLF, `\` paths in SARIF, `git.exe`. Default `run:` shell on Windows runners is **pwsh**, which shell rules don't parse | 🟠 | user is on Windows | Line-ending-aware `LineIndex`; URI normalisation; pwsh lexer; CI on 3 OSes (arch §6.1) |
| V19 | "Easy to silence" is unspecified. Without a baseline, large repos can't adopt incrementally | 🟡 | — | Inline directives, config ignores, baseline, unused-ignore report (arch §6.6) |
| V20 | "Zero findings" reads as "ready". False sense of safety | 🟠 | static analysis limits | Coverage footer (files per kind, skipped, parse errors) that also recommends simulate mode |
| V21 | No ownership or security story for a GitHub Action (supply chain, workflow-command injection, markdown injection in step summary) | 🔴 | research §7 | Part B threats T6–T8 |
| V22 | Scope creep: tree-sitter, SARIF, Action, simulate, corpus, report in ~20 weeks, one developer | 🟠 | — | Ordered milestones, explicit cut list, must-not-cut list (plan §6) |
| V23 | Ecosystem facts (GitHub SHA-256, library support) move weekly and are partly secondary-sourced | 🟠 | research §5 | Ecosystem rules are data-driven with `verified_on` and a source URL; advisory level; re-verified each release |
| V24 | Pitch suggests database-column and regex rules with no precision control. "Any 40" is noise | 🟡 | — | Require hex class or OID-ish identifier context; confidence levels; default `min-confidence=medium` |
| V25 | A dynamic mode built on env vars (`GIT_DEFAULT_HASH`, `GIT_DEFAULT_REF_FORMAT`) or `GIT_CONFIG_COUNT` overrides the scripts' own pins: env beats `-c`, and command scope beats config files. Already-fixed scripts would still "fail". The first draft of arch §8 had this flaw | 🟠 | research §3 (tested) | Inject defaults at **system scope** (`GIT_CONFIG_SYSTEM`, lowest precedence) with a self-check; env only as a marked fallback (arch §8.1) |

---

## Part B — Security threat model of the tool

**Assets:** the user's machine and CI runner; CI secrets; integrity of findings (no false all-clear); the release supply chain.

**Trust boundary:** **everything in the scanned tree is attacker-controlled**: fork PRs in CI, corpus scanning, cloned third-party code. That includes file names, contents, the repo's own `.git3-audit.toml`, and inline suppressions.

| ID | Threat | Vector | Control |
|---|---|---|---|
| T1 | Code execution during scan | Invoking `git` in a hostile repo runs repo-config programs (`core.fsmonitor`, hooks, filters); interpreter tricks | **Static scan never executes anything, including git.** gitignore handling via the `ignore` crate. No plugin loading. `#![forbid(unsafe_code)]` |
| T2 | Filesystem tricks | Symlink to `/etc/shadow` or a huge file; FIFO that blocks `open()`; device files; symlink loops | `follow_links(false)`; `symlink_metadata` check: regular files only; size cap (2 MiB default) before read |
| T3 | Resource exhaustion | 10 MB single-line file; YAML alias bomb; deep nesting; pathological shell | Size and line-length caps; event-level YAML parsing, **no alias expansion**, depth/event limits; tree-sitter cancellation via progress callback; per-file time budget |
| T4 | ReDoS | Hostile input against regexes | Rust `regex` is linear-time. No backtracking engines (`fancy-regex` banned via `cargo-deny`). Size limits if user patterns are ever allowed |
| T5 | Analyzer crash hides results | Panic in one parser kills the scan | `panic = "unwind"`; `catch_unwind` per file → diagnostic "internal error in file X". Fuzzing (cargo-fuzz) of all parsers |
| T6 | **Workflow-command injection** | File text echoed into GitHub logs: a line starting `::add-mask::`, `::error::` (fake findings), `::stop-commands::` | Escape all annotation fields (research §7). Print untrusted snippets only between `::stop-commands::<random 128-bit token>` and `::<token>::` |
| T7 | **Markdown/HTML injection** in step summary | Malicious path or snippet adds images (tracking pixels), links, fake "all clear" text | Snippets go in code spans with backtick-length-safe fencing; escape `\| < > [ ] ( ) !`; no raw HTML |
| T8 | Terminal injection | ANSI escapes in file names or contents rewrite the terminal | Replace control chars (except `\t`) with `\u{…}` escapes in human output |
| T9 | Suppression abuse | Fork PR adds `git3-audit: ignore` or edits config to hide findings | Inherent to all linters. Documented. `--no-inline-ignores`, `--config <trusted path>`, `--report-unused-ignores`; the Action can read config from the base branch |
| T10 | Simulate mode runs code | `simulate -- <cmd>` executes by design | Docs: trusted code only; the Action refuses `simulate` under `pull_request_target`, `workflow_run` and `issue_comment`, and gives the command no token |
| T11 | Supply chain (ours) | Compromised dependency, release artifact, or Action tag | Minimal deps; `cargo-deny` (advisories, licences, sources, bans); Dependabot; releases built in CI with **artifact attestations** (`actions/attest-build-provenance`); checksums verified in the Action; Action pins sub-actions by SHA; immutable releases; signed tags |
| T12 | Corpus fetch of hostile tarballs | Path traversal (`../`), absolute paths, symlink/hardlink escape, decompression bombs | Extract in a dedicated empty dir; reject absolute, `..`, links and devices; cap total bytes and entries; no secrets in that job |
| T13 | Privacy | Telemetry or leaking repo data | No network in `scan`; no telemetry ever; corpus publishes aggregates plus links, not code |
| T14 | Licence contamination | Shipping Git (GPLv2) binaries for faithful mode | Separate artifact (container) with its own source offer (upstream tag + build recipe). The tool stays MIT/Apache-2.0 |

---

## Part C — Risks of the **revised** plan

| ID | Risk | L | I | Mitigation | Trigger to act |
|---|---|---|---|---|---|
| R1 | Competitor adds SARIF/Action first | M | M | The moat is verified premises + precision numbers + report + upstream fixes, not the feature list. Re-check git3ready at each milestone | Competitor ships SARIF → reconsider D1 (contribute or merge rule data) |
| R2 | v0.1 slips past mid-January (holidays) | M | H | 20 rules but simple ones first; cut list; slip budget 1 week max | 2026-12-27 with < 50% of rules done → cut G3501 and the medium rules |
| R3 | tree-sitter-bash mis-parses real scripts | L | M | Lexical fallback with confidence downgrade on `ERROR` nodes; corpus precision tracking | Parse-error rate > 2% of shell regions in corpus |
| R4 | `saphyr-parser` spans inadequate for block scalars | ~~M~~ closed | M | Phase 0 spike; fallback to tree-sitter-yaml | **Closed 2026-12-10**: Spike 2 passed ([spikes/02](spikes/02-saphyr-yaml.md)) |
| R5 | Git changes 3.0 contents late (e.g. SHA-256 default deferred) | M | H | Premise tests; rule `status`; drift watch; messaging says "as of <date>" | Premise test fails on a new rc |
| R6 | Building the faithful Git image is harder than expected (Rust, Meson) | L | M | Start from Git's own `ci/` recipe; Debian trixie has a recent rustc | Not done by 2026-12-13 → env-only premises temporarily |
| R7 | Report misses its window | M | H | Fixed date 2027-03-15. Fallback scope: 100 repos instead of 500 | 2027-03-01 with < 100 repos labelled |
| R8 | Upstream fix for actions/checkout lands without us | M | L | Fine (good outcome). File early; the rule then checks for a minimum fixed version | — |
| R9 | Over-engineering (workspace, plugins, DSL) | M | M | One package (lib+bin) + `xtask`; rules are Rust code with static metadata; no DSL in v1 | PR adds an abstraction without a second user |
| R10 | Precision too low for adoption | M | H | Target ≥ 90% (high-confidence rules) and ≥ 70% (medium), measured on labelled corpus; default `min-confidence=medium` | A rule under target → demote confidence or disable by default |
| R11 | Solo maintainer burnout | M | M | Automation (premises, drift, release); scope discipline | — |
| R12 | Secondary-sourced claims (GitHub preview) turn out wrong | L | M | Ecosystem claims carry source plus `verified_on`; never in error-level rules | — |

### Kill / pivot criteria

- By **2027-02-05** (4 weeks after v0.1, 2 after v0.2), if there are fewer than 5 external users (issues, installs or Action uses) and the competitor has clearly better precision → stop building and contribute to it. Pivot to report + upstream fixes only.
- If Git postpones 3.0 beyond 2027 → keep the tool (rule packs keyed by version) and slow the cadence.

---

## Part D — Verification pass (2026-12-08)

A second pass re-checked every number in these docs. Each version was checked against Git's source (the first release tag containing the feature) and against local probes on 2.55. These were corrected:

| Finding | Before | After |
|---|---|---|
| Simulate precedence (V25) | env + `GIT_CONFIG_COUNT`; claimed "pins still win" | False: env beats `-c`; command scope beats config files. Redesigned to system scope (arch §8.1) |
| Version floors | `init.defaultObjectFormat` 2.45; `--object-format` 2.29; `--ref-format`/`--show-ref-format` 2.45; `--show-object-format` 2.29 | 2.47; 2.27; 2.44 (`files` only; reftable 2.45); 2.25 (arch §6.5) |
| 2.98 "object storage format" | listed without meaning | Selects the object storage backend, not the hash; hash names unchanged (research §3) |
| `ls-remote --show-object-format` fix | `fmt=$(git ls-remote …)` captured refs too | Parse the `object-format:` line (G3701) |
| SARIF locations | ≤ 10 per result | 1,000 per result, only 100 kept (research §7) |
| Rule counts | 21 in v0.1; 6 medium in v0.2 | 20 in v0.1; v0.2 adds 5 + 1 advisory |
| Reftable writes (G3102, G3104) | assumed | Writes under `refs/heads/` error out; other ref files and `.git/HEAD` writes are silently ignored (probe) |
| Fix-verification floor | git-min 2.34 vs default `--min-git` 2.25 | git-min = 2.25 |
| Kill criterion | measured 2 days after v0.2 | measured on 2027-02-05 |
| Prefilter anchors | missed `{m,40}` and `commentString` | `,40}`, `,40\}`, `commentstring` added (arch §5.3) |
