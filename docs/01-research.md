# 01 — Research: verified facts (snapshot 2026-12-08)

Every claim below is tagged:

- ✅ **verified**: checked against Git source or docs on `master`, or reproduced locally.
- 🟡 **secondary**: reported by a credible third party; no primary source was found.
- ❌ **pitch error**: the original project pitch was wrong or out of date here.

Local test machine: Git `2.55.0.windows.5`, rustc/cargo `1.99.1`.
The probe script is [`research/premise-probe.sh`](../research/premise-probe.sh); "probe #N" means its section N.

---

## 1. Timeline

| Fact | Tag | Source |
|---|---|---|
| Git 2.55.0 tagged 2026-06-29; 2.56.0 2026-09-28; 2.56.1 2026-10-23 | ✅ | upstream tags (`git ls-remote`, GitHub API) |
| Git **2.98.0-rc0 2026-11-30, rc1 2026-12-07**; version jumps from 2.56 to 2.98 | ✅ | upstream tags |
| The 2.98 release notes call it the "antepenultimate" release before Git 3.0 | ✅ | `Documentation/RelNotes/2.98.0.adoc` |
| Contributor Summit plan (Git Merge 2026, Lisbon): 2.98 in Dec 2026, then 2.99 and 3.0 together in spring 2027 | 🟡 | [GitLab: What's new in Git 2.56.0](https://about.gitlab.com/blog/whats-new-in-git-2-56-0/) |
| 2.99 is a **long-term-support** release (for platforms without Rust). 3.0 is the same code with the breaking-changes flag on, and is the base for later releases. Target is **April 2027** | 🟡 | [LWN: Looking forward to Git 2.56 and 3.0](https://lwn.net/Articles/1094575/), GitLab blog |
| `BreakingChanges.adoc` on `master` still says "no planned release date"; the doc lags the summit decision | ✅ | `Documentation/BreakingChanges.adoc` |

**Implication:** about 16–21 weeks remain until 3.0. A Git 2.98 built with `WITH_BREAKING_CHANGES=YesPlease` is a near-exact preview of 3.0 behaviour.

---

## 2. What Git 3.0 changes: ground truth from code, not blog posts

Git requires every breaking change to sit behind the compile-time switch `WITH_BREAKING_CHANGES` (Meson: `-Dbreaking_changes=true`). Git's own CI already runs a job with that switch (`ci/lib.sh`). The table below comes from grepping `master` for that switch, cross-checked against `BreakingChanges.adoc`.

| # | Change | Code gated on `master` | Status | Already hurts current Git? |
|---|---|---|---|---|
| C1 | New repos default to **SHA-256** | `hash.h` `GIT_HASH_DEFAULT` | gated ✅ | No (opt-in). The doc states the ecosystem (libraries, forges) must be ready first |
| C2 | New repos default to **reftable** ref storage | `repository.h` `REF_STORAGE_FORMAT_DEFAULT` | gated ✅ | No (opt-in since 2.45) |
| C3 | Default initial branch **`main`** | `refs.c` `repo_default_branch_name` | gated ✅ | 2.x prints a hint that names Git 3.0 |
| C4 | `safe.bareRepository` default `all` → **`explicit`** | `setup.c` | gated ✅ | No (opt-in since 2.38) |
| C5 | **Rust mandatory** to build Git | build system: Meson `rust` feature defaults to enabled; Makefile opt-out is `NO_RUST`; 3.0 removes the knobs | announced; default-on since **2.55** ✅ | **Yes.** Source builds without Rust have failed by default since 2.55 unless you opt out |
| R1 | Remove `git whatchanged` | `git.c`, `builtin/log.c` | gated ✅ | **Yes.** Dies (exit 128) without `--i-still-use-this` since **2.51** (first tag with the check ✅) |
| R2 | Remove `git pack-redundant` | `git.c` | gated ✅ | **Yes.** Dies without `--i-still-use-this` since **2.41** (commit `4406522b76`; first tag with the `die()` ✅) |
| R3 | Remove `git name-rev --stdin` | `builtin/name-rev.c` | gated ✅ | Warns. `--annotate-stdin` exists since **2.36** |
| R4 | Remove `$GIT_DIR/branches/` and `$GIT_DIR/remotes/` | `remote.c`, `builtin/remote.c` | gated ✅ | Warns ("nominated for removal") |
| R5 | Remove `core.commentChar` / `core.commentString` = `auto` | `environment.c`, `config.c`, `builtin/{commit,merge,rebase,revert}.c` | gated ✅ | Warns |
| R6 | Stop **writing** symlink refs (`core.preferSymlinkRefs=true`); reading still works | `refs/files-backend.c` | gated ✅ | — |
| R7 | Remove **grafts** (`$GIT_DIR/info/grafts`, `GIT_GRAFT_FILE`) | `commit.c` **not gated** | announced only ✅ | Hint printed |
| P1 | Accept **lowercase hex object IDs only** | only on the `seen` branch (not `master`/`next`) | **proposed** ✅ | 2.55 accepts uppercase IDs (tested) |

Explicitly **not** deprecated: `git checkout`. It stays alongside `switch`/`restore`.

**❌ Pitch errors**

- The pitch missed R4, R5 and R6, and the proposed P1.
- It framed Rust as a 3.0 break. In fact default source builds have needed Rust since 2.55.
- It also missed the highest-impact practical breakages, covered in §4: hash mismatch on init-then-fetch and init-then-push, pseudoref files, and the `.git/HEAD` stub.

---

## 3. Renames in 2.98 (affect simulate mode and fix text)

| Old (≤ 2.97) | New (≥ 2.98) | Old name in 2.98 |
|---|---|---|
| `git init --ref-format=` | `--ref-storage-format=` | deprecated alias ✅ |
| `GIT_DEFAULT_REF_FORMAT` | `GIT_DEFAULT_REF_STORAGE_FORMAT` | deprecated alias ✅ |
| `init.defaultRefFormat` | `init.defaultRefStorageFormat` | deprecated alias ✅ |
| `git repo info` key `references.format` | `references.storageFormat` | — |
| — | new: `--object-storage-format`, `init.defaultObjectStorageFormat`, `GIT_DEFAULT_OBJECT_STORAGE_FORMAT`. These pick the object **storage backend** (`extensions.objectStorage`, default `files`), **not** the hash. Hash selection is unchanged: `--object-format`, `init.defaultObjectFormat`, `GIT_DEFAULT_HASH` ✅ (`setup.c`, `builtin/init-db.c` at `v2.98.0-rc1`) | — |
| — | new: **`git ls-remote --show-object-format`** prints `object-format: <fmt>` on its own line before the refs; works on empty remotes ✅ (docs) | — |

Tested on 2.55: `init.defaultRefStorageFormat` is **silently ignored** (the repo stays `files`), and `--ref-storage-format` is rejected as an unknown option. Any tool that sets Git 3.0 defaults must therefore set **both** old and new names ✅.

Unknown config keys are ignored by every Git version. So `git -c init.defaultObjectFormat=sha1 init` is the **portable** way to pin a format: Git reads the key since **2.47** ✅; older Git ignores it, and its default is SHA-1 anyway.

**Precedence** (tested on 2.55) ✅: command-line flags > env (`GIT_DEFAULT_HASH`, `GIT_DEFAULT_REF_FORMAT`) > `-c` > `GIT_CONFIG_COUNT` > repo > global > system config > compiled-in default.

- "Repo" means the config of the repository a command works in. `git init` does not read the config of a repository around the new one (tested on 2.55, 2026-12-23), so a pin there has no effect on it.
- An exported `GIT_DEFAULT_HASH` beats a `-c` pin; only `--object-format` beats the env.
- So env vars or `GIT_CONFIG_COUNT` cannot emulate a 3.0 default faithfully: they override the script's own pins.
- A **system-scope** file (`GIT_CONFIG_SYSTEM`, Git ≥ 2.32 ✅) sits just above the compiled-in default. It applies 3.0 defaults while every user pin still wins (tested, including `safe.bareRepository`).

First-version floors were pinned by diffing Git's source at consecutive release tags; the table is in [arch §6.5](04-architecture.md#65-fix-model-version-aware-v16-adr-11).

---

## 4. Empirical probe on Git 2.55 (isolated `HOME`, no system config)

| Probe | Result | Consequence |
|---|---|---|
| `git init` with no config | branch `master`; hint says it "will change to main in Git 3.0" | — |
| reftable + SHA-256 repo: `.git/HEAD` | contains **`ref: refs/heads/.invalid`** (a stub) | Scripts that read `.git/HEAD` get garbage |
| reftable: `.git/refs/heads` | is a **regular file**, not a dir; no `packed-refs`, no `logs/` | All ref and reflog file access breaks; `test -d .git/refs/heads` flips to false |
| reftable: `.git/reftable/` | `tables.list` + `*.ref` | — |
| `git rev-parse HEAD` in a SHA-256 repo | **64** hex chars; `--short` gives 7 | 40-char assumptions break |
| empty tree / empty blob (SHA-256) | `6ef19b41…5321` / `473a0f4c…1813` (SHA-1: `4b825dc6…4904` / `e69de29b…5391`) | Hard-coded constants break |
| null OID trick `git hash-object --stdin </dev/null \| tr '0-9a-f' '0'` | 64 zeros in a SHA-256 repo | A portable replacement for hard-coded 40 zeros |
| reftable: `ORIG_HEAD`, `CHERRY_PICK_HEAD`, `AUTO_MERGE`, `REVERT_HEAD`, `REBASE_HEAD`, `BISECT_EXPECTED_REV` | **not files**; resolvable with `rev-parse` | `test -f .git/CHERRY_PICK_HEAD` breaks (common in prompts and hooks) |
| reftable: write `.git/refs/heads/x` | fails: `Not a directory` | Script errors out |
| reftable: write `.git/refs/tags/v1` (after `mkdir -p`) or `.git/packed-refs`; overwrite `.git/HEAD` | written, then **silently ignored** by Git; HEAD unchanged | Silent wrong state, no error |
| reftable: `FETCH_HEAD`, `MERGE_HEAD` | **still files** (`refs.c` special refs list) ✅ | Must **not** be flagged (avoids false positives) |
| `git init --object-format=sha256` then fetch from a SHA-1 remote | `fatal: mismatched algorithms: client sha256; server sha1` | **init-then-fetch breaks under 3.0** |
| SHA-256 repo pushes to a SHA-1 remote | `fatal: the receiving end does not support this repository's hash algorithm` | **init-then-push breaks** (deploy scripts!) |
| `git clone` of a SHA-1 remote with `GIT_DEFAULT_HASH=sha256` | clone is SHA-1 | `clone` is safe; `init`+`fetch` is not |
| `git whatchanged` / `pack-redundant` | exit 128 without `--i-still-use-this` | Already broken today |
| `git name-rev --stdin` | works, deprecation warning | — |
| `core.commentString=auto`, grafts, `.git/remotes/`, `.git/branches/` | deprecation warning or hint | — |
| `safe.bareRepository=explicit` with `git -C bare.git …` or `cd bare.git && git …` | `fatal: cannot use bare repository … (safe.bareRepository is 'explicit')` | — |
| …with `--git-dir=bare.git`, `GIT_DIR=bare.git`, `git --bare` from inside it, inside a worktree, or inside `.git/` | works | Must not be flagged |
| …commands that need no repo (`init`, `clone`, `ls-remote <path>`, `version`, `config --global`) run inside a bare dir | work | Must not be flagged |
| `GIT_CONFIG_COUNT/KEY_n/VALUE_n` injection | works, at command scope: it **overrides** the user's config-file pins | Not usable for faithful defaults |
| `GIT_CONFIG_SYSTEM=<file>` with 3.0 defaults, then `[include]` of the original system file | defaults apply; the original system, global and `-c` settings still win | Basis for simulate mode (arch §8.1) |

Git's own fix hints (authoritative replacement text):

- `whatchanged` → `git log <opts> --raw --no-merges`
- grafts → `git replace --convert-graft-file`
- legacy remotes → `git remote rename <name> <name>` (migrates to config)
- branch name → `git config --global init.defaultBranch <name>` or `git branch -m`

---

## 5. Ecosystem readiness

| Component | State | Tag |
|---|---|---|
| GitLab | SHA-256 repos supported since 2024 | ✅ [GitLab blog 2024-08-19](https://about.gitlab.com/blog/gitlab-now-supports-sha256-repositories/) |
| Forgejo / Gitea | SHA-256 supported | 🟡 LWN |
| **GitHub** | Private beta announced at Git Merge (Sep 2026). Public preview reportedly opened 2026-12-03: hash chosen per repo at creation, default still SHA-1, no conversion. GitHub CLI and Desktop cannot create SHA-256 repos yet | 🟡 ([securityonline](https://securityonline.info/github-sha-256-repositories-public-preview/), [astanahub](https://astanahub.com/en/blog/github-otkryl-publichnoe-previu-repozitoriev-git-na-sha-256-chto-proverit-v-svoikh-instrumentakh)); primary changelog not found |
| libgit2 | reftable support added; SHA-256 on by default since Aug 2026 | 🟡 LWN |
| JGit, Gitoxide | told about SHA-256 over a year ago; current status unverified | 🟡 LWN |
| go-git | SHA-256 "experimental" (Feb 2026 guide) | 🟡 |
| **actions/checkout** (`main` and latest release v7.0.1, read 2026-12-08) | `init()` passes `--object-format=sha256` **only** when the GitHub API (`tryGetRepositoryObjectFormat`) reports SHA-256. SHA-1 repos, and any API failure, get a plain `git init`. This path came from PR #2439 "Fix checkout init for SHA-256 repositories" (merged 2026-06-01; in v4.4.0, v5.1.0, v6.1.0, v7.0.1, all 2026-07-20) | ✅ source read |

**Inference to confirm in Phase 0:** on a runner whose Git defaults to SHA-256 (Git 3.0), `actions/checkout` of any SHA-1 repo does init (SHA-256), then fetch, and fails with the probe-#5 error. No upstream issue was found (searched "Git 3.0" and "object-format"). This is a high-impact upstream fix; a draft is in [`upstream/actions-checkout-issue.md`](upstream/actions-checkout-issue.md).

Other ecosystem risks are out of scope for script scanning but belong in the report:

- SHA-256 and reftable repos use `core.repositoryformatversion = 1` plus extensions.
- Libraries that only accept format 0 refuse them.
- Every `git clone` made by Git 3.0 is reftable, because ref storage is a local choice. So JGit-, go-git- and libgit2-based tools in CI and on dev machines meet reftable on day one, even for SHA-1 repos.

---

## 6. Competitive landscape ❌ ("no scanner was found" is false)

**[printemps-tokyo/git3ready](https://github.com/printemps-tokyo/git3ready)**: Rust, MIT. Created 2026-09-23; releases v0.1.0 (2026-09-24) and v0.2.0 (2026-11-11). 12 commits, **0 stars**, unmerged Dependabot PRs. Not on crates.io; installed with `cargo install --git`.

| Has | Lacks (observed in README/tree) |
|---|---|
| `scan`: ~19 regex rules (`ref-files-access`, `head-file-read`, `hex40-pattern`, `hex40-upper-bound`, `oid-fixed-width`, `sha1-constant-oid`, `sha1-object-hashing`, `master-after-init`, `embedded-bare-repo`, `bare-repo-implicit`, the removed commands, `git-source-build`) | SARIF / code-scanning output |
| `rehearse -- CMD`: env-based simulation, sets both old and new ref-format names, `--without` aspects | GitHub Action, annotations, step summary |
| `env`: checks the user's Git config | Baseline workflow |
| `git3ready:ignore [ids]`, `.git3readyignore`, `--json`, `--fail-on`, exit codes | Premise verification against a real `WITH_BREAKING_CHANGES` build |
| | init-then-fetch/push hash-mismatch rules, pseudoref rule, actions/checkout finding |
| | AST-level shell parsing (regex only), version-aware fixes |
| | Corpus data, readiness report, upstream fixes |

Other signals:

- Projects run manual "Git 3.0 readiness" epics (for example `unic/unic-agents-plugins#611`, `stravin-dev/core#114`).
- Blog explainers exist.
- Git's own breaking-changes CI job tests Git itself, not your repo.

**Name availability (crates.io sparse index + GitHub repo-name search, 2026-12-08):**

- `git3-ready`, `git3ready`, `git3-audit`, `git3lint`: free on crates.io.
- `git3-audit`, `git3lint`: no GitHub repos with those names.
- `gitcompat`, `git-preflight`: free on crates.io but taken on GitHub.
- `git3-ready` vs `git3ready` would confuse users.

---

## 7. Platform constraints (CI output)

| Constraint | Value | Tag |
|---|---|---|
| SARIF upload size | ≤ 10 MB gzip | ✅ GitHub docs |
| SARIF limits | 20 runs/file; 25,000 results/run (only the **top 5,000** shown, by severity); 25,000 rules/run; 1,000 locations/result (only 100 kept); 20 tags/rule (10 kept) | ✅ |
| Non-security rule metadata | `properties.precision`, `properties.problem.severity` (do **not** set `security-severity`) | ✅ |
| Deduplication | `partialFingerprints`. `upload-sarif` fills them in if missing; the raw API does not (causes duplicates) | ✅ |
| Code scanning availability | public repos; **private repos need a GitHub Code Security licence** | ✅ |
| `github/codeql-action` | current major `v4` | ✅ |
| Workflow command escaping | data: `%`→`%25`, `\r`→`%0D`, `\n`→`%0A`; properties also `:`→`%3A`, `,`→`%2C` | ✅ `actions/toolkit` `command.ts` |
| Injection guard | `::stop-commands::<token>` … `::<token>::` | ✅ |
| Annotation caps | 10 per type per step, 50 per job | 🟡 actions/toolkit `problem-matchers.md`; not on the official page |

---

## 8. Rust crates (crates.io sparse index, 2026-12-08)

| Crate | Version | MSRV | Use |
|---|---|---|---|
| clap | 4.6.10 | 1.85 | CLI |
| ignore / globset | 0.4.35 / 0.4.22 | 1.88 | walk + gitignore + globs |
| regex / aho-corasick / memchr / bstr | 1.13.2 / 1.1.5 / 2.8.4 / 1.14.0 | ≤1.65 | matching, prefilter |
| tree-sitter / tree-sitter-bash | 0.27.2 / 0.25.1 | 1.90 / – | shell AST |
| tree-sitter-yaml / -python | 0.7.2 / 0.25.0 | – | optional |
| tree-sitter-dockerfile | 0.2.0 (3 releases) | – | **stale; hand-written parser instead** |
| saphyr-parser / yaml-rust2 | 0.4.1 / 0.13.2 | 1.85 | YAML events with spans (spike needed) |
| serde_yaml | 0.9.34+**deprecated** | – | **avoid** |
| serde_yml | 0.0.13 | – | **avoid** (soundness and maintenance concerns) |
| serde / serde_json / toml | 1.0.229 / 1.0.157 / 0.9.8 | ≤1.76 | data |
| annotate-snippets | 0.12.18 | 1.88 | rustc-style diagnostics |
| anstream | 1.0.1 | 1.66 | colour, `NO_COLOR` |
| rayon | 1.12.0 | 1.80 | parallelism |
| blake3 | 1.8.9 | – | stable fingerprints |
| insta / assert_cmd / predicates / proptest / jsonschema / tempfile | 1.49 / 2.2.2 / 3.1.4 / 1.12 / 0.65 / 3.27 | ≤1.88 | tests |
| serde-sarif | 0.8.0 | – | optional (vs hand-rolled structs) |
| cargo-dist | 0.34.0 | – | release pipeline |

Highest MSRV of the chosen set is **1.90** (tree-sitter).

---

## 9. Open items to verify in Phase 0

1. Re-run probe #5, the reftable write/pseudoref probes, the precedence probes and the `actions/checkout` flow on a real `WITH_BREAKING_CHANGES` build of 2.98-rc. Expected: same results as on 2.55.
2. Find the primary GitHub source for the SHA-256 public preview.
3. The pitch cites mailing-list message `xmqqtt3vkhwk.fsf@gitster.g`. It could not be read: lore mirrors sit behind bot protection. Read it in a browser.
4. Spikes: `saphyr-parser` span fidelity on block scalars; compatibility of tree-sitter 0.27 with tree-sitter-bash 0.25.
5. Does `git hash-object -t tree /dev/null` work from PowerShell and cmd on Git for Windows? Verified only in Git Bash.
6. Check that `git ls-remote --show-object-format` output on git-next matches its docs.

**Resolved in the verification pass (2026-12-08):**

- Version floors were pinned from source (arch §6.5). Earlier guesses were wrong: `rev-parse --show-object-format` is 2.25 (not 2.29), `--show-ref-format` 2.44 (not 2.45), `init.defaultObjectFormat` 2.47 (not 2.45), `init --object-format` 2.27 (not 2.29). `replace --convert-graft-file` 2.18 is confirmed.
- `REVERT_HEAD`, `REBASE_HEAD` and `BISECT_EXPECTED_REV` live in the reftable backend (probe on 2.55).
