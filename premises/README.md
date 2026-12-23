# premises

Real-Git proof for every rule ([architecture §10](../docs/04-architecture.md), ADR-09). Two kinds of script:

| | Asks | Runs on |
|---|---|---|
| `G3xyy.sh` (premise) | Does the 3.0 behaviour this rule relies on really happen? | git-next (release-blocking), sim |
| `fixes/G3xyy.sh` (fix) | Does each fix the rule suggests really work? | git-min (2.25), sim, git-next |
| `G3xyy.na` | Why this rule has no runtime premise (first line is shown) | — |

Run with `cargo xtask premise`:

```sh
cargo xtask premise                          # premises, sim mode, git on PATH
cargo xtask premise --all                    # premises + fixes
cargo xtask premise --mode next --strict --git /opt/git-next/bin/git --all
cargo xtask premise --mode min --git /usr/bin/git   # fixes on old Git
cargo xtask premise G31 G3701                # filter by rule prefix
```

## Modes

| Mode | Git | What is injected | Premises | Fixes |
|---|---|---|---|---|
| `next` | a real `WITH_BREAKING_CHANGES` build ([docker/git-next](../docker/git-next/)) | nothing | all run; use `--strict` so a skip fails | run |
| `sim` | current Git ≥ 2.47 | 3.0 defaults in a system-scope config (`init.defaultObjectFormat`, `init.defaultRefFormat` + `defaultRefStorageFormat`, `init.defaultBranch`, `safe.bareRepository`) | data-driven ones run; **code-gated removals skip** (G3401–G3403, G3405–G3407) | run |
| `min` | oldest supported (2.25, `ubuntu:20.04`) | nothing | not run (old Git lacks 3.0 behaviour by design) | run; version-gated parts skip via `requires_git` |

Sim mode first runs `selfcheck.sh`: if the injected defaults do not take effect on that Git, the run stops instead of passing vacuously.

## Script contract

- bash; source `lib.sh` first (`. "$(dirname "$0")/lib.sh"`, or `../lib.sh` from `fixes/`).
- Environment: `$GIT` (binary under test), `$PREMISE_MODE`. `lib.sh` gives each script its own temp dir, an empty `HOME`, no user/system config (except the sim defaults), a fixed identity and dates, and `set -eu -o pipefail`.
- Exit 0 = holds; **77 = skipped** (`skip "reason"`, `requires_breaking_build`, `requires_git 2.36`); anything else = failed. `fail "why"` prints to stderr, which the runner shows.
- Helpers: `fresh_repo`, `commit`, `sha1_repo` (a SHA-1 repo on every Git version, standing in for today's hosted remotes), `branch_of`, `oid_len`, `assert_eq/ne/ok/fails/out_has/file/dir/absent/not_dir`.
- Never touch the network. Remotes are local repos.

## Negative control

On a Git without the 3.0 changes (`--mode next` against plain Git 2.55, 2026-12-10), 16 of the 20 premises **fail**, which shows they test something real. The other four:

- G3404 passes by design: its status is *announced*, and the premise is the deprecation notice itself.
- G3501 is n/a.
- G3407 skips on Windows (no real symlinks).
- G3402 failed as expected once the fixture had packs to inspect. Before that it passed vacuously, which is why the fixture now runs `repack`.

All fixes pass on plain 2.55 and in sim; G3701's `ls-remote --show-object-format` variant skips below 2.98.

## Rules added on 2026-12-23

G3204, G3205, G3206, G3207, G3602 and G3801 were run in `sim` (Git 2.55) only: every premise and fix passes. They have not run on git-next or on Git 2.25 yet; CI does both. G3205 has no fix script: its fix (a wider column) does not use Git, and its premise measures the size of an ID.

## Status (2026-12-11)

`next` = git-next 2.98.0-rc1 (`ghcr.io/jainprateek0603/git-next:2.98.0-rc1`), `--strict --all`: **19 premises pass, 15 fixes pass, 0 skipped**, G3501 n/a. `sim` = Git 2.55 with injected defaults.

| Rule | Premise (next) | Premise (sim) | Fix (next) | Fix (min 2.25) |
|---|---|---|---|---|
| G3101–G3105 | pass | pass | pass | pass |
| G3201–G3203 | pass | pass | pass (G3202 shares G3201) | pass |
| G3301 | pass | pass | pass | skip (needs 2.28) |
| G3401–G3403, G3405–G3407 | pass | skip (code-gated) | G3401, G3403, G3406: pass | G3401, G3406 pass; G3403 skip (needs 2.36) |
| G3404 | pass (announcement) | pass | pass | pass |
| G3501 | n/a | n/a | — | — |
| G3601 | pass | pass | pass | pass |
| G3701, G3702 | pass | pass | pass | G3702 pass; G3701 skip (needs 2.98) |

The first run on git-next found one script bug, no research error: `fixes/G3701.sh` called `ls-remote --show-object-format ../remote` from the temp dir instead of the repo dir. That step needs Git ≥ 2.98, so it had never run before. Fixed (`remote`).

The code-gated premises match the `WITH_BREAKING_CHANGES` gates in v2.98.0-rc1: `whatchanged` and `pack-redundant` are left out of the build (`Makefile`, `git.c`), `name-rev --stdin` (`builtin/name-rev.c`), `$GIT_DIR/remotes` and `branches` (`remote.c`), `commentChar=auto` dies (`config.c`), symlink HEAD is never written (`refs/files-backend.c`).

CI: `premises-next` in `ci.yml` runs `--mode next --strict --all` inside the image on every push (release-blocking).
