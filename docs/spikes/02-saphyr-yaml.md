# Spike 2: saphyr-parser 0.4 events for YAML spans

Date: **2026-12-10** (plan deadline 12-13, risk R4). Code: [spikes/yaml-events](../../spikes/yaml-events/) (throwaway, not in the workspace).
Question ([plan M0](../03-plan.md#m0--foundations--dec-813--4-pd)): do `saphyr-parser` events give exact spans for block, plain and quoted scalars, with aliases left unexpanded? **Adopt, or fall back to tree-sitter-yaml?**

## Decision

**Adopt `saphyr-parser` 0.4.1 (ADR-03 stands).** R4 closed. Two conditions:

1. **Do not trust the event span alone.** Use only `span.start` (converted from chars to bytes), then **re-derive the value from the source** while building the `SpanMap`, and compare it to the parser's value. Equal → the map is proven for that scalar. Not equal → the region is `approx` (never seen in the corpus).
2. **A fallback is still needed for files saphyr rejects** (strict YAML 1.2). It is rare (1 real CI file in 2,330, see below), but CI platforms accept it, so the file must not silently drop out: report it in the coverage footer and send its `run:`/`script:` lines to a line-based extractor.

tree-sitter-yaml is **not** needed as the primary parser.

## Corpus

2,338 local `*.yml`/`*.yaml` files (cargo registry crates' CI configs, other local projects), 22.4 MiB.

| | Result |
|---|---|
| Parsed | 2,330 / 2,338 |
| Parse errors | 8: 6 are intentionally invalid fixtures or `{{ }}` templates; **2 are a valid-in-practice CircleCI file** (`base64` crate, two versions) |
| Scalars mapped and verified | **332,690 / 332,690** (100%) |
| Shell-key scalars (`run`, `script`, `command`, …) | **4,683 / 4,683**: literal 647, plain 3,887, double 101, single 37, folded 11 |
| Scalars with escapes (`\t`, `''`, `\x41`) | 90, all mapped (escape → its source bytes) |
| Anchors / aliases | 18 / 21, none expanded |
| Max nesting depth | 11 (limit 64) |
| Walk speed | ~40 MiB/s on this throttled laptop (see spike 1 note on the machine); 0.85 s total for 22 MiB including mapping and verification |

"Verified" means: the value re-built from source bytes equals the parser's value; every direct segment's text equals the file text at its range; segments are in file order; every region byte outside a segment is a fold separator (space or newline).

## What was tested

11 behaviour tests in `spikes/yaml-events/src/main.rs`, all passing on stable and on **Rust 1.90.0** (MSRV).

| Area | Result |
|---|---|
| GHA steps | key path `jobs.build.steps.[1].run`; literal block → one segment per content line; `${{ }}` inside a block is plain text to YAML |
| Block scalars | `\|`, `\|-`, `\|+`, `>`, `>-`; explicit indent `\|2`, `- \|1`; header comment; leading blank line; more-indented lines; empty block; top-level `--- \|` with indent 0; whitespace-only lines deeper than the indent are content |
| Folded (`>`) | libyaml folding rules (space vs newline, more-indented lines kept) re-implemented; segments per line, separators unmapped |
| Plain multi-line | `git -c k=v⏎   fetch` → `git -c k=v fetch`; empty line → `\n`; trailing spaces trimmed |
| Quoted | `''` escape, `\t`, `\x41`, `é`, escaped line break; flow sequences and mappings |
| Properties | `!Tag value`, `!!str \|`, `&anchor` before the scalar |
| CRLF + Unicode | offsets are bytes; CR never inside a segment |
| Aliases | `<<: *tpl` recorded, not expanded; anchors counted |
| Multi-doc, GitLab `!reference [...]` | parsed; key paths reset per document |
| Limits | depth > 64 → `TooDeep`; file > 2 MiB → `TooBig` |

## Findings that change the design

1. **`Marker::index()` counts chars, not bytes.** Convert through a char→byte table (skipped when the file is ASCII, which almost all are).
2. **The span end is unreliable for quoted scalars.** For `key: "x"   # comment` it runs past the closing quote. Find the closing quote by scanning from the start (honouring `''` and `\"`). Plain and block span ends were correct in the corpus, but the block mapper does not need them: it stops at the first dedented non-empty line or a document marker.
3. **Spans start at node properties.** `!Ubuntu xenial` and `!!str |` spans begin at the tag. Skip `!…`/`&…` tokens before mapping.
4. **Double-quoted scalars with escapes do not need `approx`.** Each escape becomes a non-direct segment pointing at its source bytes (`\t` → 2 bytes). Architecture §6.2 said "whole region maps to the scalar start, approx"; that is now only the fallback for a verification failure.
5. **Folded and plain multi-line scalars need a rewritten region**, as spike 1 predicted, and the segment map handles them: one segment per source line, fold separators unmapped. Included ranges (spike 1) remain the cheaper option for literal blocks only.
6. **Explicit indentation indicators** (`|2`) need the parent indent, which events do not carry. The spike tries the key column, the line indent and two variants, and keeps the one that reproduces the value. None occurred in the corpus; the product can mark these `approx` if no candidate matches.
7. **saphyr is strict YAML 1.2.** A flow sequence whose `]` is dedented to the key's column (`img: [⏎ 'a'⏎ ]`) is rejected; PyYAML and CircleCI accept it. Hence condition 2.
8. **Built-in protections hold.** saphyr caps flow nesting at 255 itself ("recursion limit exceeded"); our depth limit stops 10k-deep block nesting after 65 frames in 2 ms; the 9×9 alias bomb is 114 events because nothing is expanded.

## Stress (same throttled machine)

| Input | Time | Result |
|---|---|---|
| Alias bomb 9×9 | 0.1 ms | 114 events, 72 aliases |
| `[` × 100,000 | < 0.1 ms | saphyr recursion limit |
| `k:` nested 10,000 deep | 2.4 ms | `TooDeep(65)` (streaming, stops early) |
| 2 MiB single-line plain | 5 ms | ok |
| 1 MiB literal block | 1.6 ms | ok |
| 1 MiB of `- a: 1` (600k events) | 115 ms | ok: worst case is event-heavy files |
| Unterminated `"` over 100k lines | 1.6 ms | scan error |
| 1 MiB pseudo-random YAML chars | 0.1 ms | scan error |

Event count, not bytes, drives cost. With the 2 MiB file cap the worst case is ~250 ms per file on this machine, so the 1,000,000-event limit is never the binding constraint; keep it as a backstop.

## Build cost

| Item | Value |
|---|---|
| MSRV | saphyr-parser declares 1.85; builds and tests on 1.90.0 |
| New crates | saphyr-parser, arraydeque, thiserror (already a dependency) |
| Licences | MIT OR Apache-2.0 (saphyr-parser), MIT/Apache (others) |

## Follow-ups (into M1 `extract`)

- `extract/yaml.rs`: event walk with key-path stack and limits; char→byte table; per-scalar `SpanMap` built by re-derivation and verified against the event value; mismatch → `approx`.
- Port the mapper (block, plain, quoted, properties) with these tests as fixtures, plus a fuzz target comparing re-derived value to parser value (fuzz plan in architecture §10).
- Parse failure → coverage-footer entry + line-based fallback for shell keys; fixture from finding 7.
- Literal blocks: hand the analyzer included ranges (spike 1); folded/plain/quoted: the rewritten region and its `SpanMap`.
