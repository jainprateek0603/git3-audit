#!/usr/bin/env bash
# config-from-base: fetch the config and the baseline as they are in the base
# commit. The pull request's own versions are not used, so it cannot hide its
# findings by changing them. Uses the API, because a checkout often has only
# one commit.
set -euo pipefail

# shellcheck source=action/lib.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib.sh"

if [ -z "$BASE_SHA" ]; then
  notice "config-from-base: this event has no base commit, the checked out config is used"
  set_output found false
  exit 0
fi
pattern='^([0-9a-f]{40}|[0-9a-f]{64})$'
[[ $BASE_SHA =~ $pattern ]] || fail "unexpected base commit '$BASE_SHA'"

# Path as the API wants it: from the repository root, without `.` parts.
repo_path() {
  local part out='' rest=$1/
  case $1 in
    /* | *\\* | [A-Za-z]:*) fail "config-from-base needs a path relative to the workspace, not '$1'" ;;
  esac
  while [ -n "$rest" ]; do
    part=${rest%%/*}
    rest=${rest#*/}
    case $part in
      '' | .) ;;
      ..) fail "config-from-base does not work with '..' in '$1'" ;;
      *) out=$out/$part ;;
    esac
  done
  printf '%s' "${out#/}"
}

url_encode() {
  local LC_ALL=C s=$1 i c
  for ((i = 0; i < ${#s}; i++)); do
    c=${s:i:1}
    case $c in
      [a-zA-Z0-9._/-]) printf '%s' "$c" ;;
      *) printf '%%%02X' "$(($(printf '%d' "'$c") & 255))" ;;
    esac
  done
}

work=$(mktemp -d "$RUNNER_TEMP/git3-audit-base.XXXXXXXX")

# A 404 below must mean "no such file", so first make sure that the commit
# itself can be read.
gh api "repos/$GITHUB_REPOSITORY/commits/$BASE_SHA" --jq .sha >/dev/null ||
  fail "cannot read the base commit $BASE_SHA; config-from-base needs the permission contents: read"

# get PATH NAME: 0 and $work/NAME, or 1 when the base commit has no such file.
get() {
  local err=$work/error.txt
  if gh api -H 'Accept: application/vnd.github.raw+json' \
    "repos/$GITHUB_REPOSITORY/contents/$(url_encode "$1")?ref=$BASE_SHA" \
    >"$work/$2" 2>"$err"; then
    return 0
  fi
  grep -q 'HTTP 404' "$err" || fail "cannot read $1 from the base commit: $(cat "$err")"
  return 1
}

if [ -n "$INPUT_CONFIG" ]; then
  config=$(repo_path "$INPUT_CONFIG")
else
  config=$(repo_path "$INPUT_PATH/.git3-audit.toml")
fi
if get "$config" config.toml; then
  echo "config: $config at $BASE_SHA"
  set_output config "$work/config.toml"
else
  notice "the base commit has no $config, the scan uses the defaults"
fi

if [ -n "$INPUT_BASELINE" ]; then
  baseline=$(repo_path "$INPUT_BASELINE")
  if get "$baseline" baseline.json; then
    echo "baseline: $baseline at $BASE_SHA"
    set_output baseline "$work/baseline.json"
  else
    notice "the base commit has no $baseline, all findings are reported"
  fi
fi
set_output found true
