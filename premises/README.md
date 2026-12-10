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

## Status (2026-12-10)

| Rule | Premise (sim) | Fix |
|---|---|---|
| G3101–G3105 | pass | pass |
| G3201–G3203 | pass | pass (G3202 shares G3201) |
| G3301 | pass | pass |
| G3401–G3403, G3405–G3407 | skip (code-gated) → need git-next | G3401, G3403, G3406: pass |
| G3404 | pass (announcement) | pass |
| G3501 | n/a | — |
| G3601 | pass | pass |
| G3701, G3702 | pass | pass |

Open: run on git-next (M0 exit: ≥ 5 premises passing there) once the image exists; then make `--mode next --strict` a release-blocking CI job.
