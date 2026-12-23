# 05 — Rule catalog (target: Git 3.0)

**Conventions**

- **Code** `G3xyy`, where x is the category; codes are never reused. **Slug** is kebab-case. Both are accepted in CLI flags, config and inline ignores.
- **Severity** is the impact if true: `error` = breaks under 3.0 defaults (or already broken); `warning` = breaks in common setups; `note` = advisory.
- **Confidence** is the default precision; it is lowered mechanically ([04 §6.4](04-architecture.md#64-rule-engine-and-rule-api-adr-06)).
- **Status:**
  - `enforced`: the code is gated by `WITH_BREAKING_CHANGES` on `master`.
  - `already-broken(vX)`: fails on current releases since vX.
  - `announced`: in BreakingChanges.adoc but not yet gated.
  - `proposed`: `seen` only.
- `GITDIR/…` means any git-dir spelling normalised by `paths.rs` (`.git/`, `$GIT_DIR/`, `$(git rev-parse --git-dir)/`, `--git-path`, …).
- **Default state:** `on`; `note` = runs, but reports only notes; `off` = does not run. `<code> = "on"` under `[rules]` gives a rule its own severity, and naming a severity also turns it on.
- "Fix" lists the best portable variant first. `min_git` comes from [04 §6.5](04-architecture.md#65-fix-model-version-aware-v16-adr-11).

## Summary

| Code | Slug | Sev | Conf | Status | Release |
|---|---|---|---|---|---|
| G3101 | refs-file-read | error | high | enforced (C2) | v0.1 |
| G3102 | refs-file-write | error | high | enforced (C2) | v0.1 |
| G3103 | head-file-read | error | high | enforced (C2) | v0.1 |
| G3104 | head-file-write | error | high | enforced (C2) | v0.1 |
| G3105 | pseudoref-file-access | error | high | enforced (C2) | v0.1 |
| G3201 | oid-regex-sha1-only | warning | high | enforced (C1) | v0.1 |
| G3202 | oid-regex-max-40 | warning | high | enforced (C1) | v0.1 |
| G3203 | sha1-well-known-oid | error/warning | high | enforced (C1) | v0.1 |
| G3204 | oid-length-literal-check | warning (off) | medium | enforced (C1) | v0.2 |
| G3205 | oid-fixed-width-storage | warning (off) | medium | enforced (C1) | v0.2 |
| G3206 | oid-fixed-width-slice | warning (off) | medium | enforced (C1) | v0.2 |
| G3207 | sha1-object-hashing | warning (off) | medium | enforced (C1) | v0.2 |
| G3301 | master-after-unpinned-init | error | high/medium | enforced (C3) | v0.1 |
| G3401 | removed-whatchanged | error | high | already-broken(2.51) | v0.1 |
| G3402 | removed-pack-redundant | error | high | already-broken(2.41) | v0.1 |
| G3403 | removed-name-rev-stdin | error | high | enforced (R3) | v0.1 |
| G3404 | removed-grafts | warning | high | announced (R7) | v0.1 |
| G3405 | removed-legacy-remote-dirs | error/warning | high | enforced (R4) | v0.1 |
| G3406 | removed-comment-char-auto | error | high | enforced (R5) | v0.1 |
| G3407 | removed-prefer-symlink-refs | warning | high | enforced (R6) | v0.1 |
| G3501 | git-source-build-needs-rust | error/warning | medium | already-broken(2.55) / C5 | v0.1 |
| G3601 | bare-repo-implicit-discovery | error | high/medium | enforced (C4) | v0.1 |
| G3602 | embedded-bare-repo | warning (note) | high | enforced (C4) | v0.2 |
| G3701 | init-then-fetch-hash-mismatch | error | high/medium | enforced (C1) | v0.1 |
| G3702 | init-then-push-hash-mismatch | error | high/medium | enforced (C1) | v0.1 |
| G3801 | actions-checkout-default-hash | note (off) | medium | ecosystem advisory | v0.2 |

v0.1 ships 20 rules. v0.2 adds 5 (G3204–G3207 medium-confidence, G3602) plus the G3801 advisory. Watchlist items are at the end.

---

## G31xx — Ref storage (reftable default)

For G3101–G3105:

- `GITDIR` is `.git`, `$GIT_DIR`, or a variable whose name says so (`$gitdir`, `$git_common_dir`, `$__git_repo_path`). `$x/packed-refs` and `$x/<pseudoref>` count for any variable.
- Silent when the unit keeps to the files backend: every `git init` in it asks for `--ref-format=files`, or it names Git's `REFFILES` test prerequisite. Stale `*.lock` files are silent too.
- Lower confidence when the unit mentions `reftable`: it most likely handles both.
- `warning` when a path is built but its use is not visible.

### G3101 `refs-file-read`

- **Fires on:** Read/List/Exists access to `GITDIR/refs/**`, `GITDIR/packed-refs`, `GITDIR/logs/**`, through redirects, file commands or language APIs.
  - `cat .git/refs/heads/main`
  - `ls .git/refs/tags`
  - `grep -q v1 .git/packed-refs`
  - `test -f .git/refs/heads/$b`
  - `find .git/refs -type f`
  - `tail -1 .git/logs/HEAD`
  - `open(os.path.join(r, ".git", "refs", "heads", b))`
- **Silent:**
  - ref *names* given to git: `git rev-parse --verify -q refs/heads/main`, `git for-each-ref refs/tags`;
  - strings not used as paths (`echo refs/heads/x`, `print(".git/refs/heads/x")`);
  - `test -d .git/refs` and `mkdir .git/refs`: the directory itself still exists;
  - `.git/FETCH_HEAD`, `.git/config`.
- **Why:** reftable keeps refs and reflogs in `GITDIR/reftable/`. `GITDIR/refs/heads` becomes a *file*; `packed-refs` and `logs/` do not exist (probe ✅).
- **Fix** (all versions):
  - one ref: `git rev-parse -q --verify refs/heads/<b>`;
  - existence: `git show-ref --verify --quiet refs/heads/<b>`;
  - list: `git for-each-ref --format='%(objectname) %(refname)' refs/heads/`;
  - reflog: `git reflog show <ref>` or `git log -g <ref>`.
- **Premise:** default repo on git-next → `! test -d .git/refs/heads && ! test -e .git/packed-refs && ! test -e .git/logs`, and `rev-parse --verify` succeeds.

### G3102 `refs-file-write`

- **Fires on:** Write/Append/Delete/Move/mkdir under the same paths.
  - `echo "$sha" > .git/refs/heads/x`
  - `rm .git/refs/tags/v1`
  - `mv .git/refs/heads/a .git/refs/heads/b`
  - `sed -i '/old/d' .git/packed-refs`
- **Silent:** `git update-ref …`, `git branch -D …`.
- **Why:** as G3101. Under reftable, writes below `refs/heads/` fail with `Not a directory` (`refs/heads` is a file). Other ref files (`refs/tags/…` after `mkdir -p`, `packed-refs`) are written but **silently ignored** by Git (probe ✅ on 2.55).
- **Fix** (all versions):
  - create/update: `git update-ref refs/heads/x "$sha"`;
  - delete: `git update-ref -d refs/tags/v1` (or `git tag -d`, `git branch -D`);
  - rename: `git branch -m a b`;
  - many refs atomically: `git update-ref --stdin`.
- **Premise:** on git-next, `echo $oid > .git/refs/heads/x` fails; after writing `.git/refs/tags/v1`, `git rev-parse -q --verify refs/tags/v1` fails.

### G3103 `head-file-read`

- **Fires on:** *content* reads of `GITDIR/HEAD`.
  - `cat .git/HEAD`
  - `sed 's#ref: refs/heads/##' .git/HEAD`
  - `read -r h < .git/HEAD`
  - `grep -q master .git/HEAD`
  - `open('.git/HEAD').read()`
- **Silent:** existence checks (`test -f .git/HEAD`, `[ -e .git/HEAD ]`). The stub file still exists, so repo-detection idioms keep working.
- **Low confidence** (hidden by default): a path built in code whose use is not visible (`p = os.path.join(d, ".git", "HEAD")`).
- **Why:** under reftable, `GITDIR/HEAD` contains `ref: refs/heads/.invalid` (probe ✅).
- **Fix:**
  - branch: `git symbolic-ref -q --short HEAD` (all versions; exit 1 when detached) or `git branch --show-current` (≥ 2.22);
  - commit: `git rev-parse HEAD`.
- **Premise:** `cat .git/HEAD` = `ref: refs/heads/.invalid` and `symbolic-ref --short HEAD` = `main` on git-next.

### G3104 `head-file-write`

- **Fires on:**
  - `echo "ref: refs/heads/dev" > .git/HEAD`
  - `printf 'ref: %s\n' "$r" > "$GIT_DIR/HEAD"`
  - `sed -i … .git/HEAD`
- **Why:** HEAD lives in the reftable stack. Overwriting the stub does not move HEAD, and Git reports no error (probe ✅ on 2.55 reftable).
- **Fix:** `git symbolic-ref HEAD refs/heads/<b>`; detached: `git update-ref --no-deref HEAD <oid>`; or `git switch <b>`.
- **Premise:** overwrite the stub, then `symbolic-ref HEAD` is unchanged on git-next.

### G3105 `pseudoref-file-access`

- **Fires on:** any file access to `GITDIR/{ORIG_HEAD, CHERRY_PICK_HEAD, REVERT_HEAD, REBASE_HEAD, AUTO_MERGE, BISECT_EXPECTED_REV}`.
  - `[ -f .git/CHERRY_PICK_HEAD ]` (shell prompts, hooks)
  - `cat .git/ORIG_HEAD`
  - `os.path.exists(".git/REBASE_HEAD")`
- **Silent:**
  - `FETCH_HEAD` and `MERGE_HEAD`: special refs, still files (`refs.c` ✅, probe ✅);
  - state files that are not refs: `MERGE_MSG`, `MERGE_MODE`, `SQUASH_MSG`, `BISECT_LOG`, `BISECT_START`, `BISECT_TERMS`, `BISECT_NAMES`, `rebase-merge/`, `rebase-apply/`, `sequencer/`, `COMMIT_EDITMSG`.
- **Why:** under reftable these refs live in the backend (probe ✅ on 2.55 for all six names).
- **Fix:** `git rev-parse -q --verify CHERRY_PICK_HEAD >/dev/null` (state test); `git rev-parse ORIG_HEAD` (value). All versions.
- **Premise:** per name on git-next.

---

## G32xx — Object IDs (SHA-256 default: 64 hex chars)

Literal rules apply to string and regex literals in code, to arguments of `grep`/`egrep`/`sed`/`awk`/`perl`/`[[ =~ ]]` in shell, and to YAML scalars.

### G3201 `oid-regex-sha1-only`

- **Fires on:** a hex character class (`[0-9a-f]`, `[a-f0-9]`, `[0-9a-fA-F]`, `[[:xdigit:]]`, Ruby `\h`) with exact `{40}`, or BRE `\{40\}`.
  - `re.compile(r"^[0-9a-f]{40}$")`
  - `/^[a-f0-9]{40}$/`
  - `grep -E '^[0-9a-f]{40}$'`
  - `[[ $s =~ ^[0-9a-f]{40}$ ]]`
  - `sed -n 's/^\([0-9a-f]\{40\}\).*/\1/p'`
- **Silent:**
  - `{40,64}`, `[0-9a-f]{40}([0-9a-f]{24})?`, `(?:[0-9a-f]{40}|[0-9a-f]{64})`, `{64}`;
  - non-hex classes (`[0-9]{40}`).
- **Why:** SHA-256 object IDs are 64 hex chars (probe ✅).
- **Severity:** `warning`. It matters only where SHA-256 IDs flow through, for example when validating IDs from a GitHub SHA-1-only API.
- **Fix:** `[0-9a-f]{40}(?:[0-9a-f]{24})?` (exactly 40 or 64). BRE: `[0-9a-f]\{40\}\([0-9a-f]\{24\}\)\{0,1\}`. Better still, ask Git: `git rev-parse -q --verify "$x^{object}"`.
- **Premise:** `git rev-parse HEAD | wc -c` = 65 on git-next.

### G3202 `oid-regex-max-40`

- **Fires on:** a hex class with `{m,40}`. Example: abbreviated-or-full patterns `[0-9a-f]{7,40}`.
- **Fix:** `{m,64}`.
- **Premise:** as G3201.

### G3203 `sha1-well-known-oid`

- **Fires on:** literals `0000000000000000000000000000000000000000` (null OID), `4b825dc642cb6eb9a060e54bf8d69288fbee4904` (empty tree), `e69de29bb2d1d6434b8b29ae775ad8c2e48c5391` (empty blob).
- **Severity:**
  - `error` in hook files (`pre-receive`, `update`, `post-receive`, `pre-push`, `reference-transaction`) and CI/shell units;
  - `warning` in shell text that is only data: `echo`/`printf` output not piped to a program that uses it, here-documents, longer texts given to an unknown command;
  - `warning` elsewhere.
  - Confidence drops to medium for 40 zeros in files that never mention git, and to low for code literals that also hold another SHA-1 ID (test data).
- **Why:** SHA-256 values differ. Null OID is 64 zeros; empty tree is `6ef19b41…5321`; empty blob is `473a0f4c…1813` (probe ✅).
- **Fix** (all versions):
  - null OID, length-agnostic test: `case $oid in *[!0]*) … ;; *) # all zeros ;; esac`, or `zero=$(git hash-object --stdin </dev/null | tr '0-9a-f' '0')`;
  - empty tree: `$(git hash-object -t tree /dev/null)`;
  - empty blob: `$(git hash-object -t blob /dev/null)`. Verified in bash; PowerShell is an open item.

### G3204 to G3207: shared rules

- **Default:** off, until their precision is known on the M5 corpus (first numbers: [dogfood.md](dogfood.md)). Turn one on with `G3204 = "on"` under `[rules]`.
- **Names.** An *OID-ish* name stands for one object ID. It is split into words (`headSha` → `head`, `sha`):
  - `sha`, `oid`, `object_id`, `commit_id`, `tree_hash`, `headsha`, and `commit` alone or with words such as `new`, `parent`, `id`;
  - `hash`, `sha1`, `rev`, `revision` also name other things: confidence −1 in a file that never mentions Git (`github.com` in an import does not count);
  - never plurals (`len(commits) == 40` counts commits), and never with a word such as `message`, `author`, `short`, `count`, `sha256`.
- **Silent** when a bare `64` or SHA-256 appears within 3 lines (G3205: SHA-256 within 1 line; G3207: within 10, in shell 5).
- **Where:** source code, interpolated strings, shell in every file kind, Makefile recipes, PowerShell. Not in `.cmd`/`.bat`.

### G3204 `oid-length-literal-check` (v0.2, medium, off)

- **Fires on:** `len(x) == 40`, `${#x} -eq 40`, `x.length === 40`, `strlen(x) == 40`, `x.len() == 40`, `x.size() == 40`, `$x.Length -eq 40`, also with `!=`, `>` and `<=`, with the 40 on the left, and in `assertEqual(len(x), 40)`.
- **Silent:** `<` and `>=`: a longer ID still counts as full.
- **Not seen:** `[ $(printf %s "$sha" | wc -c) -eq 40 ]`, `case 40:`, a named constant (`const hashLen = 40`).
- **Fix:** accept 40 or 64, or branch on `git rev-parse --show-object-format`.
- **Premise:** `${#sha}` = 64 on git-next.

### G3205 `oid-fixed-width-storage` (v0.2, medium, off)

- **Fires on:** `CHAR(40)`, `VARCHAR(40)`, `BINARY(20)`, `max_length=40`, `limit: 40`, `@db.Char(40)`, `String(40)`, `[20]byte`, `[u8; 20]`, `byte[20]`, `char sha[41]` (C), `gorm:"size:40"`, when the same declaration names an OID-ish identifier. In SQL this is the column; SQL is also read in strings, scripts, recipes and YAML. For a C array only its own name counts.
- **Low confidence:** 20 bytes under `hash`, `sha1` or `rev`, even in a file that mentions Git: any SHA-1 digest has that size.
- **Silent:** `hash[20]` next to a hash context (`SHA1_CTX *ctx`): the output of a SHA-1 implementation.
- **Not seen:** a column whose name and type are on different YAML lines (Liquibase).
- **Fix:** widen to 64 chars or 32 bytes. Existing rows stay valid; new SHA-256 repos need the room.
- **Premise:** an ID has more than 40 digits and 32 bytes on git-next.

### G3206 `oid-fixed-width-slice` (v0.2, medium, off)

- **Fires on:** `${x:0:40}`, `x[:40]`, `x[0..40]`, `substr(x,1,40)`, `.substring(0, 40)`, `$x[0..39]` on OID-ish variables, or when the result is assigned to one (`sha = line[:40]`). `cut -c1-40`, `head -c40` and `awk '{print substr($1,1,40)}'` behind a Git command that prints full IDs or `echo "$sha"`. Also loose-object splits `${x:2:38}` / `x[2:40]`.
- **Silent:** `git log --oneline | cut -c1-40` (cuts text, not an ID).
- **Fix:** take the whole field (`cut -f1`); don't truncate full IDs. Loose path is `${oid:0:2}/${oid:2}`. Prefer `git cat-file` over reading `objects/` directly.
- **Premise:** 40 digits are not the ID, and `update-index --cacheinfo` rejects them; the loose object has 62 digits after the folder.

### G3207 `sha1-object-hashing` (v0.2, medium, off)

- **Fires on:** hand-rolled object hashing, i.e. a SHA-1 computation (`sha1(`, `sha1.New`, `'sha1'`, `SHA1_Update`, …; not the bare name, as in `format.SHA1`) within 10 lines of a `"blob <len>\0"`, `"tree …"`, `"commit …"`, `"tag …"` or `"%s %d\0"` header (`hashlib.sha1(b"blob %d\0" …)`, `createHash('sha1').update('blob ' + …)`, `printf 'blob %s\0' … | sha1sum`).
- **Fix:** `git hash-object [-t type] --stdin` (respects the repo's format), or support both algorithms.
- **Premise:** SHA-1 over the header and content is not what `git hash-object` prints on git-next.

---

## G33xx — Default branch (`main`)

### G3301 `master-after-unpinned-init`

- **Model:** unit events ([04 §6.3](04-architecture.md#63-analysis-from-text-to-facts)).
- **Fires when** an `Init{pins.branch = none}` is followed, in the same execution unit and the same (or maybe-same) directory, by local use of `master`:
  - (a) revision or branch arguments that need `refs/heads/master`: `checkout`/`switch` (unless a fetch from a configured remote happened before, because checkout's remote-branch guess then creates it), `log`, `rev-parse`, `merge`, `rebase`, `reset`, `diff`, `show`, `branch -u`, `format-patch`, `refs/heads/master`;
  - (b) `push <remote> master` or `master:<dst>`, where the **source** side is local `master`;
  - (c) variant: a bare repo created in the unit receives a push of a non-`main` branch and is later cloned in the same unit. The clone has no checkout because the remote HEAD names a missing branch. Confidence medium.
- **Silent:**
  - pinned init (`-b`, `--initial-branch`, `-c init.defaultBranch=…`, earlier `git config [--global] init.defaultBranch …`);
  - explicit creation (`checkout -b master`, `switch -c master`, `branch -m master`);
  - `HEAD:master` (destination only);
  - remote-tracking refs (`origin/master`);
  - repos obtained by `git clone`;
  - `show-ref` after a fetch, which only asks whether the branch exists;
  - any `master` with no init in the unit.
- **Why:** 3.0 names the first branch `main` (C3; `refs.c` ✅).
- **Fix:**
  - pin: `git -c init.defaultBranch=master init` (portable) or `git init -b master` (≥ 2.28);
  - or stop hard-coding: `b=$(git symbolic-ref --short HEAD)`;
  - or adopt `main` and pin it with `-b main`.
- **Premise:** `git init r && git -C r symbolic-ref --short HEAD` = `main` on git-next.

---

## G34xx — Removed commands and features

### G3401 `removed-whatchanged`

- **Fires on:**
  - any `GitCall` with sub `whatchanged`, including the dashed form `git-whatchanged` and list forms (`["git","whatchanged"]`);
  - aliases expanding to it (`[alias] wc = whatchanged`, `alias.wc=whatchanged`).
  - It still fires when `--i-still-use-this` is passed.
- **Status:** dies without `--i-still-use-this` since **2.51** (first tag with the check ✅; exit 128 on 2.55); removed in 3.0.
- **Fix** (Git's own hint; all versions): `git log --raw --no-merges <opts>`.

### G3402 `removed-pack-redundant`

- **Fires on:** sub `pack-redundant`.
- **Status:** dies without `--i-still-use-this` since **2.41** (commit `4406522b76` ✅).
- **Fix:** remove the call. Use `git repack -a -d` or `git gc` to consolidate packs.

### G3403 `removed-name-rev-stdin`

- **Fires on:** sub `name-rev` with an argument exactly `--stdin`.
- **Silent:** `--annotate-stdin`.
- **Fix:** `git name-rev --annotate-stdin` (≥ 2.36 ✅). If `min_git < 2.36`, the message suggests feature detection (`case $(git name-rev -h 2>&1) in *annotate-stdin*) …`, which also works under `pipefail`: `-h` exits 129), because no single spelling works everywhere.

### G3404 `removed-grafts`

- **Fires on:** any access to `GITDIR/info/grafts`; setting or exporting `GIT_GRAFT_FILE` (✅ `environment.h`).
- **Status:** `announced`. Not yet gated in code, so the severity is warning.
- **Fix** (Git's own hint): `git replace --convert-graft-file` once, or `git replace --graft <commit> [<parent>…]`.

### G3405 `removed-legacy-remote-dirs`

- **Fires on:** any access to `GITDIR/remotes/**` or `GITDIR/branches/**`. These are root-level dirs; **not** `refs/remotes/`, which is G3101.
- **Severity:** `error` for writes; `warning` for reads and existence checks, because an absent directory is normal.
- **Silent:** deleting them (`rm -rf .git/branches`), which stays harmless.
- **Fix:** `git remote add <name> <url>`. To migrate existing entries (Git's hint): `git remote rename <name> <name>`.

### G3406 `removed-comment-char-auto`

- **Fires on:** `core.commentChar` or `core.commentString` set to `auto` (case-insensitive) through any of:
  - gitconfig files;
  - `git config [scope] [set] core.commentChar auto`;
  - `-c core.commentChar=auto`;
  - `GIT_CONFIG_KEY_n`/`VALUE_n` pairs.
- **Fix:** use a fixed character (`git config core.commentChar ';'`) or unset the key.

### G3407 `removed-prefer-symlink-refs`

- **Fires on:** `core.preferSymlinkRefs` set to a truthy value (`true`, `yes`, `on`, `1`) via the same sources.
- **Why:** 3.0 stops *writing* symlink symrefs; reading still works.
- **Fix:** remove the setting; read symrefs with `git symbolic-ref`.

---

## G35xx — Build

### G3501 `git-source-build-needs-rust`

- **Fires when** a Dockerfile stage or shell unit:
  1. obtains Git source: `git clone …git/git(.git)` from GitHub or kernel.org, a download of `git-<ver>.tar.{gz,xz}` from kernel.org mirrors, or similar;
  2. builds it: `make … [install]`, `./configure`, `meson setup`/`ninja` in that tree;
  3. and shows **no Rust toolchain evidence** in the same stage or its `FROM` ancestry: `rustup`, `cargo`, `rustc`, distro package installs containing `rust`/`rustc`/`cargo`, or `FROM rust:*`.
- **Silent:** GitHub workflows without a job `container:` (hosted runner images ship Rust, except `ubuntu-slim`, which is reported); builds in `contrib/` or `Documentation/`; documentation-only `make` targets.
- **Version** is parsed from the tarball name, `--branch vX`, `ARG/ENV GIT_VERSION=X`:
  - ≥ 2.55, unknown or `master` → `error`;
  - < 2.55 → `warning` ("breaks when bumped").
- **Opt-outs:** `NO_RUST=…` or `-Drust=disabled` → `warning` "opt-out removed in Git 3.0".
- **Fix:**
  - Debian/Ubuntu: `apt-get install -y rustc cargo`; Alpine: `apk add rust cargo`; Fedora: `dnf install rust cargo`; or rustup.
  - Git's minimum is in its `Cargo.toml` `rust-version` (1.49.0 on `master`, 2026-12-08 ✅).
  - Platforms without Rust: stay on the **2.99 LTS**.
- **Premise:** `n/a` (build-system fact; ✅ Makefile/Meson on `master`).

---

## G36xx — Bare repository discovery (`safe.bareRepository=explicit`)

### G3601 `bare-repo-implicit-discovery`

- **Fires on:** a git command run *inside* a bare repo without explicit selection: `git -C X …`, or `cd X` followed by git commands in that scope.
- **X is bare when:**
  - it was created in the unit (`git init --bare X`, `git clone --bare|--mirror … X`) → confidence high;
  - or its name ends in `.git` and is not `.git` itself → confidence medium.
- **Silent:**
  - `--git-dir=X`, `GIT_DIR=X` (prefix or export), `git --bare …`, `-c safe.bareRepository=all`, an earlier `git config --global safe.bareRepository all`, also in a file of the tree that the script sources;
  - commands that don't discover a repo (`init`, `clone`, `ls-remote <url>`, `version`, `config --global`; probe ✅);
  - **hook files**, because Git exports `GIT_DIR` to hooks.
- **Why:** C4. Probe ✅ shows `fatal: cannot use bare repository … (safe.bareRepository is 'explicit')`.
- **Fix:** `git --git-dir=X <cmd>` or `GIT_DIR=X git <cmd>` (all versions). For trusted repos only: `git -c safe.bareRepository=all -C X <cmd>` (portable: the key is ignored before 2.38, where behaviour is already permissive).
- **Premise:** `git -C bare.git rev-parse` fails on git-next, and `--git-dir` succeeds.

### G3602 `embedded-bare-repo` (v0.2, notes by default)

- **Fires on:** a directory in the scanned tree that looks like a bare repo (a valid `HEAD` + `objects/` + `refs/`, not named `.git`). The finding is at its `HEAD`. With `--files-from`, only when that file is listed.
- **Default:** a note, because the rule sees the repository and not how it is used. `G3602 = "on"` makes it a warning.
- **Low confidence** when its `config` says `bare = false`: the Git directory of a normal repository under another name (`.gitted`), which tests rename to `.git` before use.
- **Ignoring:** only with an `[[ignore]]` entry; `HEAD` holds no comments.
- **Fix:** always address it with `--git-dir`; or create fixtures at test time (`git init --bare "$tmp/x.git"`), and still use `--git-dir`.
- **Premise:** `git -C tests/x.git log` fails on git-next; `--git-dir` and `git clone` work.

---

## G37xx — Hash mismatch across `init` and the network (highest real-world impact)

### G3701 `init-then-fetch-hash-mismatch`

- **Fires when** `Init{pins.object_format = none}` is followed, in the same unit and directory, by `fetch`, `pull` or `remote add -f` from a remote that is **not** a repo created in the same unit. One finding per init.
  - Example (the CI idiom for fetching one SHA): `git init src && cd src && git remote add origin "$URL" && git fetch --depth 1 origin "$SHA"`.
- **Silent:**
  - pinned format (`--object-format`, `-c init.defaultObjectFormat`, `GIT_DEFAULT_HASH`, earlier `config`), also in a file of the tree that the script sources;
  - local remotes created in the unit, since both sides share the new default. An unexplained remote name or variable counts as one when the unit, or a file it sources, also runs `git init --bare` for another repository;
  - `git clone`.
- **Confidence:** high when the remote is a URL (`https://`, `ssh://`, `git@`, `git://`) or a URL-named variable; otherwise medium.
- **Why:** 3.0 makes the new repo SHA-256. A SHA-1 server answers `fatal: mismatched algorithms: client sha256; server sha1` (probe ✅). Most GitHub repos are SHA-1.
- **Fix:**
  1. `git clone [--depth 1] [--branch X] URL dir`, which adopts the remote's format (probe ✅);
  2. pin when the remote is known SHA-1: `git init --object-format=sha1` (≥ 2.27; beats any env) or `git -c init.defaultObjectFormat=sha1 init` (portable; loses to an exported `GIT_DEFAULT_HASH`);
  3. detect (≥ 2.98): `fmt=$(git ls-remote --show-object-format "$URL" | sed -n 's/^object-format: //p')`, then `git init --object-format="$fmt"`. The `object-format:` line is printed before the refs.
- **Premise:** on git-next, `git init a && git -C a fetch <sha1-remote>` fails.

### G3702 `init-then-push-hash-mismatch`

- **Fires when** `Init{pins.object_format = none}` (then commits) is followed by `push` to a remote that is not created in the unit.
  - Classic gh-pages deploy: `cd dist && git init && git add -A && git commit -m deploy && git push -f "$REMOTE" HEAD:gh-pages`. Often also triggers G3301.
- **Why:** pushing SHA-256 to SHA-1 fails with `the receiving end does not support this repository's hash algorithm` (probe ✅).
- **Fix:** `git init --object-format=sha1` (≥ 2.27) or `git -c init.defaultObjectFormat=sha1 init` (portable) when the target is SHA-1. Alternatively, clone the target branch and commit into it.
- **Premise:** on git-next, push from a fresh init to a SHA-1 bare repo fails.

---

## G38xx — Ecosystem advisories (data-driven, off by default)

### G3801 `actions-checkout-default-hash` (v0.2, off)

- **Fires on:** a workflow or composite action using `actions/checkout` at a version not known to pin the object format for SHA-1 repos. One finding per file. Table `KNOWN_FIXED`: empty; verified on 2026-12-08.
- **Silent** when an earlier step of the job sets the format, or `env:` has `GIT_DEFAULT_HASH: sha1`.
- **Why:** as of v7.0.1, checkout passes `--object-format=sha256` only for SHA-256 repos (source ✅). Under Git 3.0 defaults, SHA-1 repos are initialised as SHA-256 and the fetch fails (seen with the real action on git-next, [draft issue](upstream/actions-checkout-issue.md)).
- **Mitigation** until a fixed release exists: a step **before** `actions/checkout` that runs `git config --global init.defaultObjectFormat sha1`. Git ≥ 2.47 reads the key; older Git defaults to SHA-1 anyway. On self-hosted runners, set it once for the runner user. When a fixed release ships, the rule recommends upgrading.

---

## Watchlist (not implemented until merged to `next`/`master`)

| ID | Item | Trigger to implement |
|---|---|---|
| W1 | Lowercase-only hex OIDs (P1, `seen`): uppercase OID literals passed to git; `tr a-f A-F` or `.upper()` applied to OIDs | lands in `next` |
| W2 | Any new BreakingChanges item | drift watch opens an issue |

## Deliberately **not** rules (false-positive traps)

- `git checkout` (explicitly kept by Git).
- `master` with no `git init` in scope.
- `.git/FETCH_HEAD` / `.git/MERGE_HEAD` access.
- Existence checks of `.git/HEAD` or `.git`.
- `.git/config` parsing (still a file). Note that new repos gain `extensions.objectFormat`, `extensions.refStorage` and `core.repositoryformatversion = 1`.
- 7-char abbreviations.
- `git clone` (adopts the remote's hash).
