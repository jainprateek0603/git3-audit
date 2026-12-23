# git3-audit: planning docs

Plan and architecture for a Rust CLI that finds code broken by Git 3.0 before it ships. Name decided in [D2](03-plan.md#d2--name) (earlier working name: `git3-ready`).

| Doc | What's in it |
|---|---|
| [01-research.md](01-research.md) | Verified facts as of 2026-12-08: timeline, the exact 3.0 change list (from code gated by `WITH_BREAKING_CHANGES`), local probe results, ecosystem, competitor, CI platform limits, crates |
| [02-red-team.md](02-red-team.md) | 25 weaknesses in the pitch and the first draft; security threat model (14 threats); risk register; kill/pivot criteria; corrections from the verification pass |
| [03-plan.md](03-plan.md) | Strategy and positioning, release scope, dated milestones M0–M7, definition of done, cut list, metrics, decision log, launch plan |
| [04-architecture.md](04-architecture.md) | System design: pipeline, facts model, execution units, rule API, version-aware fixes, suppression, SARIF/GitHub output, simulate and faithful mode, Action, verification architecture, security controls, ADRs |
| [05-rules.md](05-rules.md) | Rule catalog: 20 rules for v0.1, 5 more + 1 advisory for v0.2 (5 of them off by default), watchlist, deliberate non-rules |
| [rules/](rules/README.md) | One page per implemented rule, generated from the rule metadata by `cargo xtask docs-gen` |
| [dogfood.md](dogfood.md) | Scan of 20 public repositories: findings, false positives fixed, speed, known limits |
| [spikes/01-tree-sitter-bash.md](spikes/01-tree-sitter-bash.md) | Spike 1 result: tree-sitter-bash adopted; corpus error rates, perf, design rules for `analyze` |
| [spikes/02-saphyr-yaml.md](spikes/02-saphyr-yaml.md) | Spike 2 result: saphyr-parser adopted; verified span maps for every scalar style, strict-YAML fallback |
| [upstream/actions-checkout-issue.md](upstream/actions-checkout-issue.md) | Draft upstream issue (not filed) |
| [../research/premise-probe.sh](../research/premise-probe.sh) | Script that reproduced the premises on Git 2.55; seed of the premise tests |

## TL;DR

- **When:** Git 2.98 is in rc now. **2.99 LTS + 3.0 ship together around April 2027.** 3.0 is the same code with the breaking flag flipped, so a `WITH_BREAKING_CHANGES` build today is a close preview.
- **Pitch corrections:**
  - A Rust competitor exists (`git3ready`, 0 stars, regex-only).
  - Three removals were missing (`$GIT_DIR/branches|remotes`, `commentChar=auto`, `preferSymlinkRefs`).
  - Rust breaks default source builds **since 2.55**, not only at 3.0.
- **Biggest real breakage found:** `git init` followed by `fetch` or `push` against SHA-1 remotes fails under 3.0. This hits deploy scripts, the CI "fetch one SHA" idiom, and **actions/checkout** (verified from its source + a local simulation; to confirm on a real breaking build).
- **Differentiators:**
  - AST facts instead of regex;
  - premise tests against real breaking-build Git (release-blocking);
  - version-aware fixes;
  - SARIF / Action / baseline;
  - a simulate mode that respects the scripts' own pins, plus a real breaking-build mode;
  - a public readiness report plus upstream fixes.
- **Dates:** v0.1 2027-01-08 · v0.2 01-22 · v0.3 02-05 · v0.4 03-05 · report 03-15 · v1.0 at 3.0 GA.

## Decisions

1. ~~**D1**~~ decided 2026-12-08: **build our own, differentiated (option A)**.
2. ~~**D2**~~ decided 2026-12-08: name is **`git3-audit`**.
