# Shared setup for premise and fix scripts. Sourced, never run.
#
# Contract (run by `cargo xtask premise`, see premises/README.md):
#   $GIT           the git binary under test (absolute path)
#   $PREMISE_MODE  next | sim | min
#                    next: a real WITH_BREAKING_CHANGES build; nothing injected
#                    sim:  current Git with the 3.0 defaults injected at system
#                          scope (data-driven changes only; code-gated removals skip)
#                    min:  the oldest supported Git (2.25); fix scripts only
#   exit 0 = holds, 77 = skipped (reason on the last stdout line), else = failed.

set -eu
set -o pipefail

: "${GIT:?GIT must point at the git binary under test}"
: "${PREMISE_MODE:?PREMISE_MODE must be next, sim or min}"

W=$(mktemp -d "${TMPDIR:-/tmp}/premise.XXXXXX")
trap 'rm -rf "$W"' EXIT
cd "$W"

# Isolation: no user or system config, no inherited repo, fixed identity.
export HOME="$W/home"
mkdir -p "$HOME"
export GIT_CONFIG_GLOBAL="$HOME/.gitconfig"
: >"$GIT_CONFIG_GLOBAL"
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_CEILING_DIRECTORIES \
  GIT_DEFAULT_HASH GIT_DEFAULT_REF_FORMAT GIT_DEFAULT_REF_STORAGE_FORMAT GIT_CONFIG_COUNT \
  GIT_CONFIG_PARAMETERS GIT_GRAFT_FILE 2>/dev/null || true
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
export GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z'
export GIT_TERMINAL_PROMPT=0 GIT_EDITOR=true GIT_PAGER=cat LC_ALL=C
export GIT_ADVICE=0

if [ "$PREMISE_MODE" = sim ]; then
  # Git 3.0 defaults (BreakingChanges C1-C4), both naming generations.
  # System scope, so the scripts' own pins (flags, -c, env) still win.
  unset GIT_CONFIG_NOSYSTEM
  export GIT_CONFIG_SYSTEM="$W/git3-defaults"
  cat >"$GIT_CONFIG_SYSTEM" <<'EOF'
[init]
	defaultObjectFormat = sha256
	defaultRefFormat = reftable
	defaultRefStorageFormat = reftable
	defaultBranch = main
[safe]
	bareRepository = explicit
EOF
else
  export GIT_CONFIG_NOSYSTEM=1
fi

git() { "$GIT" "$@"; }

# ---------------------------------------------------------------- outcomes

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

skip() {
  echo "SKIP: $*"
  exit 77
}

# The behaviour only exists in a real breaking build (code-gated removal).
requires_breaking_build() {
  [ "$PREMISE_MODE" = next ] || skip "needs a WITH_BREAKING_CHANGES build (code-gated)"
}

# git version as a comparable integer: 2.36.1 -> 2036001
git_version_num() {
  git version | sed -n 's/^git version \([0-9]*\)\.\([0-9]*\)\.\{0,1\}\([0-9]*\).*/\1 \2 \3/p' |
    { read -r a b c; echo $((a * 1000000 + b * 1000 + ${c:-0})); }
}

# requires_git 2.36  -> skip when the binary is older
requires_git() {
  want=$(echo "$1" | { IFS=. read -r a b c; echo $((a * 1000000 + b * 1000 + ${c:-0})); })
  [ "$(git_version_num)" -ge "$want" ] || skip "needs git >= $1 (have $(git version | cut -d' ' -f3))"
}

# ---------------------------------------------------------------- asserts

assert_eq() { [ "$1" = "$2" ] || fail "${3:-values differ}: got '$1', want '$2'"; }
assert_ne() { [ "$1" != "$2" ] || fail "${3:-values equal}: both '$1'"; }

# assert_ok "what" cmd args...   /  assert_fails "what" cmd args...
assert_ok() {
  what=$1; shift
  "$@" >"$W/.out" 2>&1 || fail "$what: expected success, got exit $? ($(head -c 300 "$W/.out"))"
}
assert_fails() {
  what=$1; shift
  if "$@" >"$W/.out" 2>&1; then fail "$what: expected failure, but it succeeded"; fi
}
# Output of the last assert_ok/assert_fails contains a fixed string.
assert_out_has() { grep -qF -- "$1" "$W/.out" || fail "output lacks '$1': $(head -c 300 "$W/.out")"; }

assert_file() { [ -f "$1" ] || fail "expected a regular file: $1"; }
assert_dir() { [ -d "$1" ] || fail "expected a directory: $1"; }
assert_absent() { [ ! -e "$1" ] || fail "expected no such path: $1"; }
assert_not_dir() { [ ! -d "$1" ] || fail "expected not a directory: $1"; }

# ---------------------------------------------------------------- fixtures

# fresh_repo DIR: `git init` with no pins (the defaults under test) + 2 commits.
fresh_repo() {
  git init -q "$1"
  commit "$1" one
  commit "$1" two
}

# commit DIR [MSG]: commit a change to file f.
commit() {
  echo "${2:-c}" >>"$1/f"
  git -C "$1" add f
  git -C "$1" commit -q -m "${2:-c}"
}

# sha1_repo DIR [--bare]: a SHA-1 repo on every Git, with one commit unless bare.
# Stands in for "most remotes today" (GitHub, GitLab are SHA-1).
sha1_repo() {
  if [ "$(git_version_num)" -ge 2027000 ]; then
    git init -q --object-format=sha1 ${2:-} "$1"
  else
    git init -q ${2:-} "$1"
  fi
  [ "$(git --git-dir="$(git_dir_of "$1" "${2:-}")" rev-parse --show-object-format 2>/dev/null || echo sha1)" = sha1 ] ||
    fail "sha1_repo: $1 is not sha1"
  if [ -z "${2:-}" ]; then commit "$1" remote; fi
}

git_dir_of() { if [ -n "${2:-}" ]; then echo "$1"; else echo "$1/.git"; fi; }

# Current branch, portable to 2.25.
branch_of() { git -C "$1" symbolic-ref --short HEAD; }

# Length of a full object ID in repo DIR (40 or 64).
oid_len() { git -C "$1" rev-parse HEAD | tr -d '\r\n' | wc -c | tr -d ' '; }
