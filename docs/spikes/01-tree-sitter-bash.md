# Spike 1: tree-sitter 0.27 + tree-sitter-bash 0.25 for shell facts

Date: **2026-12-09** (plan deadline 12-11). Code: [spikes/sh-ast](../../spikes/sh-ast/) (throwaway, not in the workspace).
Question ([plan M0](../03-plan.md#m0--foundations--dec-813--4-pd)): parse a script, walk commands and redirects, map spans. **AST or lexer?**

## Decision

**Adopt tree-sitter-bash (ADR-02 stands), with the lexer as a mandatory second path, not an optional one.** D4 (shell part) decided.

The AST gives what the rules need and a lexer cannot give cheaply:

- quoting and `\` continuations resolved;
- comments, `echo "git …"`, `printf`, arrays and `cat <<EOF` bodies correctly *not* treated as calls;
- `$(…)`, subshells, functions, `if`, `case` and pipelines recursed;
- redirect operators and targets, and `[ -f … ]` tests, as structured nodes.

Error recovery is coarse (see finding 3), so `lex_fallback` has to carry real weight.

## What was tested

14 behaviour tests in `spikes/sh-ast/src/main.rs`, all passing on stable and on **Rust 1.90.0** (MSRV).

| Area | Result |
|---|---|
| Git globals | `git -C repo -c k=v --no-pager whatchanged -p` → sub `whatchanged`, globals in order, args after |
| Continuations | `git \`⏎`-c …=sha1 \`⏎`init \`⏎`site` → one call, exact args |
| Not calls | `# git …`, `echo "git …"`, `echo 'git init && …'`, `command -v git`, `args=(git …)`, `printf … git init`, `cat <<EOF` body: **no** GitCall |
| Prefix unwrapping | `sudo -u bot env -i GIT_DIR=x nice -n 5 timeout 30 git init` → env captured; `\git`, `/usr/bin/git.exe`, `git-whatchanged`, `xargs -n1 git rm`; `"$GIT"` and `${GIT:-git}` → dynamic exe |
| Control flow | function + `if` + `$(…)` + `\|\|` + pipeline + `case` → all 4 calls, in source order |
| Nested shell strings | `docker run img sh -c '…'`, `bash -lc "…"`, `eval '…'` re-parsed with **included ranges**, so the spans are file offsets |
| Heredoc → shell | `ssh host bash -s <<'EOF'` body re-parsed as a region; `cat <<EOF` body is not |
| Redirects / tests | `> .git/HEAD` (static), `< "$(git rev-parse --git-dir)/HEAD"` (dynamic target, inner git call found), `3>>log`, `[ -f .git/refs/heads/master ]`, `[[ -d $GIT_DIR/branches ]]` |
| CRLF | CRLF script parses with **0 errors**; byte spans exact; `LineIndex` (LF/CRLF/lone CR) gives correct lines |
| GHA `${{ }}` | normalised same-length → 0 errors, spans identical to the raw text (the normalisation is required) |
| YAML block scalar | one included range per line, indent excluded → `run: \|` body parses in place, `\` continuation joins across lines, **no SpanMap needed** |
| Errors | see finding 3 |

## Corpus

| Corpus | Shell files | With ≥ 1 ERROR/MISSING | Commands degraded | **GitCalls degraded** |
|---|---|---|---|---|
| Git for Windows 2.55 install (Git's own scripts + MSYS tools) | 113 (0.6 MiB) | 28 (24.8%) | 263 / 5,821 (4.5%) | **2 / 271 (0.74%)** |
| cargo registry, all `*.sh` (CI and dev scripts) | 76 (0.1 MiB) | 0 | 0 / 1,076 | 0 / 27 |

Grammar gaps found in **valid** scripts (these feed the fallback test set):

- `<<\DOC_END` (a backslash-quoted heredoc delimiter);
- `((gzip …) … )`: a nested subshell opened with `((` is read as arithmetic;
- case patterns `?*' '?*)` and `'')`;
- zsh-only `${(M)…}` inside a zsh branch of `git-completion.bash`.

Two problems were in the spike itself, not in the grammar:

- Tcl files that use the `#!/bin/sh` + `exec wish` trick were classified as shell. Classification must look past line 1.
- `eval "…$var…"` was re-parsed as a region. Only re-parse `'…'`, or `"…"` with no expansions; otherwise mark the region `approx`.

## Findings that change the design

1. **Never call `Node::parent()` while walking.** tree-sitter computes it by walking down from the root, so an "inside ERROR?" check through parents made the walk O(depth³). A script 500 `$(…)` deep took **42 s**, against 8 ms after the fix. Walk with one `TreeCursor` and keep path state (an ERROR depth counter) on a stack.
2. **Cap copied text.** Copying every word's raw text is O(n²) on deep `$( $( … ) )`. 50k levels took 9 s, then 1.3 s after capping raw text at 256 bytes.
3. **Error recovery is not statement-local.** One bad line can wrap the whole `program` in `ERROR` (`git-merge-resolve`: ERROR at 1:1), and an unterminated quote or `$((` swallows every later line. So:
   - "degraded" must be decided per statement, by re-lexing the **lines** an ERROR covers, not "any ERROR ancestor";
   - commands outside those lines keep full confidence;
   - after a cancelled parse, the whole region goes to the lexer.
4. **Included ranges replace most of the SpanMap.**
   - `Parser::set_included_ranges` parses parts of the file with the node offsets left as file offsets.
   - Use it for `sh -c`, `eval`, heredocs fed to a shell, and YAML block scalars (`|`).
   - Folded (`>`) and plain multi-line scalars join lines with a space, not a newline, so they still need a rewritten region. That goes to Spike 2.
5. **Cancellation works.**
   - The `ParseOptions` progress callback stopped a 1 MiB parse 5.3 ms after a 5 ms budget.
   - The parser must be `reset()` after a halted parse, or the next parse resumes it; the spike does this. After the reset, the parser was reused cleanly.
   - Heavy error recovery is where the budget is hit: 20k broken heredocs (~260 KiB) went past 2 s.
6. **GHA expression normalisation is required.** Without it, every `${{ }}` produces ERROR nodes.

## Performance

This laptop was heavily throttled during the spike: Balanced power plan, 2.4 GHz, background load. An FNV-1a calibration loop ran at **47–56 MiB/s**, about 20× below a normal core. Absolute times below are from this machine. Ratios are what carry over.

| Measure (same machine, same inputs) | Result |
|---|---|
| tree-sitter-bash parse | 0.3–4 MiB/s, noisy (≈ 6–30 MiB/s per core once normalised: an **estimate**) |
| Quote-aware lexer (fallback shape) | 40–630 MiB/s: **~100–300×** faster than the parse |
| Facts walk | 1–3× the parse time (spike code, not tuned) |
| 1 MiB realistic script / 1 MiB single line | 1.7 s / 3.1 s |
| 50k nested `$( )` / 50k subshells | 1.1 s / 0.34 s (after fixes 1–2) |
| 1 MiB random bytes / 20k unbalanced `"$("` | 1.1 s / 0.17 s |

Budget check: the prefilter sends only anchor-hitting regions to the parser. A 10k-file repo has well under 5 MiB of such shell, which fits "< 1 s on 8 cores" even at the low estimate. The real number is measured in M1 on a CI runner with the `hyperfine` benchmark, not on this laptop.

## Build cost

| Item | Value |
|---|---|
| MSRV | tree-sitter 0.27.2 declares `rust-version = 1.90`; spike builds and tests on 1.90.0 (watch for 1.91+ std APIs such as `floor_char_boundary`) |
| Windows | builds with MSVC via `cc`, no extra setup |
| Release binary | 1.7 MB for the spike; the `tree-sitter-bash` static lib is 1.45 MB |
| New crates | tree-sitter, tree-sitter-bash, tree-sitter-language, streaming-iterator, regex (+ automata/syntax, already likely via `ignore`), cc + find-msvc-tools (build), serde_json (build) |
| Licences | MIT (all) |

## Follow-ups (into M1 `analyze`)

- `sh_ast.rs`:
  - single-cursor walk with no `parent()`;
  - ERROR spans → line set → `lex_fallback`;
  - per-statement `Degraded`;
  - raw-text cap.
- Nested regions through included ranges; re-parse only literal strings.
- `lex_fallback` fixtures from the grammar gaps above.
- Classifier: Tcl `exec wish|tclsh` trick → not shell.
- Corpus metric for R3: **degraded GitCall rate** (target ≤ 2%) beside the file error rate.
- Spike 2: folded and plain multi-line YAML scalars need a rewritten region (newline → space), not raw included ranges.
