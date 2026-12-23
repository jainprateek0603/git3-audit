#!/usr/bin/env bash
# Tests of the action's scripts: bash action/test.sh <git3-audit binary> [part]
#
# Parts: install, inputs, scan, simulate, compare, git-next (they can run at the
# same time); default: all.
# Runs offline. A release is faked in a temporary folder and `gh` is a stub
# that records its arguments. So this proves that the scripts stop when a check
# fails, not that a real release passes: that needs the first release.
set -euo pipefail

binary=${1:?usage: bash action/test.sh <git3-audit binary> [install|inputs|scan|simulate|compare|git-next]}
part=${2:-all}
case $part in all | install | inputs | scan | simulate | compare | git-next) ;; *) echo "unknown part: $part" >&2; exit 2 ;; esac
binary=$(cd "$(dirname "$binary")" && pwd)/$(basename "$binary")
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/.." && pwd)
# shellcheck source=action/lib.sh
. "$here/lib.sh"

# Runner variables, when this is not a runner.
if [ -z "${RUNNER_OS:-}" ]; then
  case $(uname -s) in
    Linux) RUNNER_OS=Linux ;;
    Darwin) RUNNER_OS=macOS ;;
    *) RUNNER_OS=Windows ;;
  esac
  case $(uname -m) in
    arm64 | aarch64) RUNNER_ARCH=ARM64 ;;
    *) RUNNER_ARCH=X64 ;;
  esac
fi
export RUNNER_OS RUNNER_ARCH

tmp=$(mktemp -d)
trap 'rm -rf "${tmp:?}"' EXIT
# On Windows the binary and curl need `C:/…`, not `/tmp/…`.
native() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else printf '%s' "$1"; fi; }
tmp=$(native "$tmp")
binary=$(native "$binary")
mkdir "$tmp/bin" "$tmp/release"

export GITHUB_OUTPUT=$tmp/output GITHUB_STEP_SUMMARY=$tmp/summary.md
export GITHUB_REPOSITORY=owner/repo GH_LOG=$tmp/gh.log GH_FILES=$tmp/base GH_FAIL='' GH_TOKEN=test-token
# The defaults of action.yml.
export INPUT_BINARY='' INPUT_VERSION='' INPUT_CONFIG_FROM_BASE=false INPUT_INLINE_IGNORES=true
export INPUT_REPORT_UNUSED_IGNORES=false INPUT_DENY_BLANKET_IGNORES=false INPUT_SARIF=false
export INPUT_SIMULATE='' INPUT_SIMULATE_ONLY='' INPUT_SIMULATE_WITHOUT='' INPUT_SIMULATE_COMPARE=false
export INPUT_SIMULATE_GIT='' EVENT_NAME=push GIT_NEXT=''
real_path=$PATH
stub_path=$(cd "$tmp/bin" && pwd):$PATH

cat >"$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$GH_LOG"
case $1 in
  attestation) [ "$GH_FAIL" != attestation ] || { echo "no attestations found" >&2; exit 1; } ;;
  api)
    [ "$GH_FAIL" != api ] || { echo "gh: Forbidden (HTTP 403)" >&2; exit 1; }
    for a in "$@"; do
      case $a in
        */contents/*)
          f=${a#*/contents/}
          f=$GH_FILES/${f%%\?*}
          [ -f "$f" ] || { echo '{"message":"Not Found"}'; echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
          cat "$f"
          ;;
      esac
    done
    ;;
esac
STUB
chmod +x "$tmp/bin/gh"

passed=0 failed=0
ok() { passed=$((passed + 1)); echo "ok    $1"; }
bad() {
  failed=$((failed + 1))
  echo "FAIL  $1"
  # Broken up, so that the runner does not take a line for a command.
  sed -e 's/::/: :/g' -e 's/^/      | /' "$tmp/log"
}
# run CODE NAME COMMAND…: runs with fresh output files and a fresh RUNNER_TEMP,
# checks the exit code.
run() {
  local want=$1 name=$2 code=0
  shift 2
  RUNNER_TEMP=$(mktemp -d "$tmp/runner.XXXXXXXX")
  export RUNNER_TEMP
  : >"$GITHUB_OUTPUT"
  : >"$GITHUB_STEP_SUMMARY"
  : >"$GH_LOG"
  PATH=$stub_path "$@" >"$tmp/log" 2>&1 || code=$?
  if [ "$code" = "$want" ]; then ok "$name"; else
    echo "exit code $code, expected $want" >>"$tmp/log"
    bad "$name"
  fi
}
has() { if grep -qF -- "$2" "$1"; then ok "  $3"; else bad "  $3"; fi; }
hasnt() { if grep -qF -- "$2" "$1"; then bad "  $3"; else ok "  $3"; fi; }
is() { if [ "$1" = "$2" ]; then ok "  $3"; else echo "got '$1', expected '$2'" >"$tmp/log"; bad "  $3"; fi; }
output() { sed -n "s/^$1=//p" "$GITHUB_OUTPUT"; }
install() { env "$@" bash "$here/install.sh"; }
# No output means that no later step gets a binary.
nothing_installed() {
  is "$(output binary)" "" "no binary for the next step"
  is "$(find "$RUNNER_TEMP" -name unpacked | wc -l | tr -d ' ')" 0 "nothing unpacked"
}

if [ "$part" = all ] || [ "$part" = install ]; then

# --- action.yml -------------------------------------------------------------

expr='$''{{'
: >"$tmp/log"
if grep -E '^ *(- )?run:' "$root/action.yml" | grep -F "$expr" >/dev/null; then bad "no expression in a run line"; else ok "no expression in a run line"; fi
if grep -qE '^ *(- )?run: *[|>]' "$root/action.yml"; then bad "every run is one line"; else ok "every run is one line"; fi
if grep -E '^ *(- )?uses:' "$root/action.yml" | grep -vE '@[0-9a-f]{40}([0-9a-f]{24})? # v[0-9.]+$' >/dev/null; then bad "actions pinned by SHA"; else ok "actions pinned by SHA"; fi
for v in GIT3_AUDIT_TEST_BASE_URL GIT3_AUDIT_TEST_OPT; do
  has "$root/action.yml" "$v: \"\"" "$v is emptied in action.yml"
done
# The step that runs the command, up to the next one.
sed -n '/- name: Simulate Git 3.0/,/^ *run:/p' "$root/action.yml" >"$tmp/step"
has "$tmp/step" simulate.sh "found the step that simulates"
if grep -qiE 'token|secrets' "$tmp/step"; then bad "no token in the step that simulates"; else ok "no token in the step that simulates"; fi

# --- install.sh -------------------------------------------------------------

version=$("$binary" --version)
version=${version#git3-audit }
target=$(target_for "$RUNNER_OS" "$RUNNER_ARCH")
name=git3-audit-$target
release=$tmp/release

# A release archive like cargo-dist makes it: .tar.xz with a top folder, .zip
# without.
mkdir -p "$tmp/pack/$name"
case $target in
  *-windows-*)
    archive=$name.zip
    cp "$binary" "$tmp/pack/git3-audit.exe"
    # The tar of Windows writes zip files.
    (cd "$tmp/pack" && "$(cygpath "$SYSTEMROOT")/System32/tar.exe" -a -cf "$archive" git3-audit.exe)
    ;;
  *)
    archive=$name.tar.xz
    cp "$binary" "$tmp/pack/$name/git3-audit"
    (cd "$tmp/pack" && tar -cJf "$archive" "$name")
    ;;
esac
printf '%s *%s\n\n' "$(sha256_of "$tmp/pack/$archive")" "$archive" >"$tmp/pack/$archive.sha256"
restore() { cp "$tmp/pack/$archive" "$tmp/pack/$archive.sha256" "$release/"; }
restore

case $release in
  /*) export GIT3_AUDIT_TEST_BASE_URL=file://$release ;;
  *) export GIT3_AUDIT_TEST_BASE_URL=file:///$release ;;
esac

run 0 "install: a good release, version from Cargo.toml" install
is "$("$(output binary)" --version)" "git3-audit $version" "the binary runs"
has "$GH_LOG" "--repo $REPO --signer-workflow $SIGNER_WORKFLOW --source-ref refs/tags/v$version --deny-self-hosted-runners" "attestation bound to repository, workflow and tag"
run 0 "install: version input with v" install INPUT_VERSION="v$version"

printf x >>"$release/$archive"
run 2 "install: changed archive" install
has "$tmp/log" "checksum of $archive is wrong" "says why"
is "$(cat "$GH_LOG")" "" "stops before the attestation"
nothing_installed
restore

for sum in "" "0000" "$(printf '%064d' 0) *other.zip" "<html>not found</html>"; do
  printf '%s\n' "$sum" >"$release/$archive.sha256"
  run 2 "install: checksum file '${sum:0:12}'" install
  nothing_installed
done
rm "$release/$archive.sha256"
run 2 "install: no checksum file" install
nothing_installed
restore

run 2 "install: attestation fails" install GH_FAIL=attestation
has "$tmp/log" "attestation of $archive could not be verified" "says why"
nothing_installed

rm "$release/$archive"
run 2 "install: no such release" install
nothing_installed
restore

run 2 "install: http is refused" install GIT3_AUDIT_TEST_BASE_URL=http://127.0.0.1:9
nothing_installed
for v in 1.0 latest ../../evil '1.0.0/../x' $'1.0.0\n::add-mask::x'; do
  run 2 "install: version '${v//$'\n'/ }'" install INPUT_VERSION="$v"
  is "$(grep -c '^::' "$tmp/log")" 1 "one workflow command"
done
run 2 "install: another version than asked for" install INPUT_VERSION=99.0.0
is "$(output binary)" "" "no binary for the next step"
run 2 "install: unknown platform" install RUNNER_ARCH=ARM
run 2 "install: misspelt boolean" install INPUT_SARIF=yes
run 2 "install: misspelt boolean, own binary" install INPUT_INLINE_IGNORES=False INPUT_BINARY="$binary"
run 2 "install: own binary is missing" install INPUT_BINARY="$tmp/none"
run 0 "install: own binary" install INPUT_BINARY="$binary"
is "$("$(output binary)" --version)" "git3-audit $version" "the binary runs"
is "$(cat "$GH_LOG")" "" "gh not called"

# The real gh, with a token in REAL_GH_TOKEN: our fixture has no attestation,
# so it must be refused.
if [ -n "${REAL_GH_TOKEN:-}" ]; then
  stub_path=$real_path
  run 2 "install: real gh refuses a file without attestation" install GH_TOKEN="$REAL_GH_TOKEN"
  stub_path=$(cd "$tmp/bin" && pwd):$PATH
  has "$tmp/log" "checksum ok" "got to the attestation"
  has "$tmp/log" "HTTP 404" "GitHub knows no attestation of it"
  nothing_installed
else
  echo "skip  install: real gh (no REAL_GH_TOKEN)"
fi

for t in Linux/X64 Linux/ARM64 macOS/X64 macOS/ARM64 Windows/X64 Windows/ARM64; do
  has "$root/dist-workspace.toml" "\"$(target_for "${t%/*}" "${t#*/}")\"," "$t is released"
done

fi
if [ "$part" = all ] || [ "$part" = inputs ]; then

# The checks of the inputs for simulate, before anything is downloaded.
sim='INPUT_SIMULATE=make test'
for event in pull_request_target workflow_run issue_comment ''; do
  run 2 "install: simulate for the event '$event'" install "$sim" EVENT_NAME="$event"
  has "$tmp/log" "input simulate" "says why"
  nothing_installed
  is "$(cat "$GH_LOG")" "" "stops before the download"
done
run 2 "install: simulate for pull_request_target, own binary" install "$sim" EVENT_NAME=pull_request_target INPUT_BINARY="$binary"
is "$(output binary)" "" "no binary for the next step"
run 0 "install: pull_request_target without simulate" install EVENT_NAME=pull_request_target INPUT_BINARY="$binary"
for event in push pull_request merge_group schedule workflow_dispatch; do
  run 0 "install: simulate for the event $event" install "$sim" EVENT_NAME="$event" INPUT_BINARY="$binary"
done
run 2 "install: simulate without a command" install $'INPUT_SIMULATE= \n\t' INPUT_BINARY="$binary"
run 2 "install: simulate-compare misspelt" install "$sim" INPUT_SIMULATE_COMPARE=yes INPUT_BINARY="$binary"
for v in INPUT_SIMULATE_ONLY=main INPUT_SIMULATE_WITHOUT=main INPUT_SIMULATE_COMPARE=true INPUT_SIMULATE_GIT=git-next; do
  run 2 "install: $v without simulate" install "$v" INPUT_BINARY="$binary"
done
run 2 "install: simulate-only with simulate-without" install "$sim" INPUT_SIMULATE_ONLY=main INPUT_SIMULATE_WITHOUT=bare INPUT_BINARY="$binary"
run 2 "install: simulate-only with simulate-git" install "$sim" INPUT_SIMULATE_ONLY=main INPUT_SIMULATE_GIT=/x/git INPUT_BINARY="$binary"
for p in Linux/X64:0 Linux/ARM64:2 macOS/ARM64:2 Windows/X64:2; do
  q=${p%:*}
  run "${p#*:}" "install: git-next on $q" install "$sim" INPUT_SIMULATE_GIT=git-next INPUT_BINARY="$binary" RUNNER_OS="${q%/*}" RUNNER_ARCH="${q#*/}"
done

fi
if [ "$part" = all ] || [ "$part" = scan ]; then

# --- scan.sh ----------------------------------------------------------------

export BINARY=$binary INPUT_PATH=. INPUT_FAIL_ON=error INPUT_MIN_GIT='' INPUT_MIN_CONFIDENCE=''
export INPUT_CONFIG='' INPUT_BASELINE='' INPUT_FILES_FROM='' INPUT_SARIF_CATEGORY=git3-audit
export BASE_FOUND='' BASE_CONFIG='' BASE_BASELINE='' BASE_SHA=''
scan() { env "$@" bash "$here/scan.sh"; }

mkdir -p "$tmp/work/my dir" "$tmp/clean" "$tmp/base/my%20dir"
cd "$tmp/work"
printf '#!/bin/sh\ncat .git/HEAD\n' >"my dir/deploy.sh"
printf '#!/bin/sh\necho hello\n' >"$tmp/clean/ok.sh"

run 0 "scan: findings do not fail the scan step" scan
is "$(output exit-code)" 1 "exit code 1 is passed on"
has "$tmp/log" "::error file=my dir/deploy.sh,line=2" "annotation"
has "$GITHUB_STEP_SUMMARY" G3103 "step summary"
has "$(output sarif-file)" '"ruleId": "G3103"' "SARIF"
has "$(output sarif-file)" '"id": "git3-audit/"' "SARIF category"
run 0 "scan: folder with a space" scan INPUT_PATH="my dir" INPUT_FAIL_ON=never
is "$(output exit-code)" 0 "fail-on never"
run 0 "scan: nothing found" scan INPUT_PATH="$tmp/clean"
is "$(output exit-code)" 0 "exit code 0"
printf 'my dir/none.sh\n' >"$tmp/list"
run 0 "scan: files-from" scan INPUT_FILES_FROM="$tmp/list"
is "$(output exit-code)" 0 "only listed files"

for bad_input in INPUT_FAIL_ON=all INPUT_MIN_GIT=x INPUT_CONFIG=none.toml INPUT_BASELINE=none.json \
  INPUT_PATH=none INPUT_PATH=--no-config BINARY= INPUT_CONFIG_FROM_BASE=true; do
  run 2 "scan: $bad_input" scan "$bad_input"
  is "$(output exit-code)" "" "no result"
done
# shellcheck disable=SC2016
run 2 "scan: shell code in an input" scan 'INPUT_PATH=$(touch pwned); touch pwned'
is "$(find "$tmp" -name 'pwned*')" "" "it did not run"

"$binary" baseline . >/dev/null
run 0 "scan: baseline" scan INPUT_BASELINE=.git3-audit-baseline.json
is "$(output exit-code)" 0 "known finding is hidden"
mv .git3-audit-baseline.json "$tmp/base/baseline.json"
printf '#!/bin/sh\ncat .git/HEAD # %s: ignore\n' git3-audit >"$tmp/clean/ignored.sh"
run 0 "scan: deny-blanket-ignores" scan INPUT_PATH="$tmp/clean" INPUT_DENY_BLANKET_IGNORES=true
is "$(output exit-code)" 1 "exit code 1"
run 0 "scan: without inline ignores" scan INPUT_PATH="$tmp/clean" INPUT_INLINE_IGNORES=false
is "$(output exit-code)" 1 "exit code 1"

# --- base-config.sh ---------------------------------------------------------

base() { env "$@" bash "$here/base-config.sh"; }
sha=1111111111111111111111111111111111111111
# The pull request brings a config that turns the rule off.
printf '[rules]\nG3103 = "off"\n' >.git3-audit.toml
run 0 "scan: the pull request's own config hides the finding" scan
is "$(output exit-code)" 0 "exit code 0"

run 0 "base: no config in the base" base BASE_SHA=$sha
is "$(output found)" true "found the base"
is "$(output config)" "" "no config"
run 0 "scan: with the base's missing config" scan INPUT_CONFIG_FROM_BASE=true BASE_FOUND=true
is "$(output exit-code)" 1 "the pull request's config is not used"

cp .git3-audit.toml "$tmp/base/my%20dir/.git3-audit.toml"
run 0 "base: config of a folder, and a baseline" base BASE_SHA=$sha INPUT_PATH="./my dir/" INPUT_BASELINE=baseline.json
has "$GH_LOG" "repos/owner/repo/contents/my%20dir/.git3-audit.toml?ref=$sha" "path is encoded"
config=$(output config) baseline=$(output baseline)
run 0 "scan: with the base's config" scan INPUT_CONFIG_FROM_BASE=true BASE_FOUND=true BASE_CONFIG="$config"
is "$(output exit-code)" 0 "it is used"
run 0 "scan: with the base's baseline" scan INPUT_CONFIG_FROM_BASE=true BASE_FOUND=true BASE_BASELINE="$baseline"
is "$(output exit-code)" 0 "it is used"

# `ü` as bytes, so that this file does not depend on the locale.
run 0 "base: other characters in a path" base BASE_SHA=$sha INPUT_CONFIG=$'\303\274?&#%.toml'
has "$GH_LOG" 'contents/%C3%BC%3F%26%23%25.toml?ref=' "path is encoded"
run 0 "base: event without a base" base
is "$(output found)" false "says so"
run 2 "base: API fails" base BASE_SHA=$sha GH_FAIL=api
is "$(output found)" "" "no result"
run 2 "base: path outside the repository" base BASE_SHA=$sha INPUT_PATH=../x
has "$tmp/log" "::error" "says why"
run 2 "base: absolute path" base BASE_SHA=$sha INPUT_CONFIG=/etc/x.toml

# --- result.sh --------------------------------------------------------------

export SIMULATE_RESULT='' SIMULATE_TEXT=''
result() { env "$@" bash "$here/result.sh"; }
run 0 "result: 0" result EXIT_CODE=0
run 1 "result: 1" result EXIT_CODE=1
run 2 "result: missing" result EXIT_CODE=
sim='INPUT_SIMULATE=make test'
run 0 "result: 0, simulation passed" result EXIT_CODE=0 "$sim" SIMULATE_RESULT=passed SIMULATE_TEXT=fine
run 1 "result: 0, simulation failed" result EXIT_CODE=0 "$sim" SIMULATE_RESULT=failed SIMULATE_TEXT="it fails"
has "$tmp/log" "::error title=git3-audit simulate::it fails" "its own message"
hasnt "$tmp/log" "findings at or above" "no message about findings"
run 1 "result: 1, simulation passed" result EXIT_CODE=1 "$sim" SIMULATE_RESULT=passed SIMULATE_TEXT=fine
hasnt "$tmp/log" "::error title=git3-audit simulate" "no message about the simulation"
run 1 "result: both failed" result EXIT_CODE=1 "$sim" SIMULATE_RESULT=failed SIMULATE_TEXT="it fails"
has "$tmp/log" "findings at or above" "message about findings"
has "$tmp/log" "::error title=git3-audit simulate::it fails" "message about the simulation"
run 2 "result: no result of the simulation" result EXIT_CODE=0 "$sim"
run 2 "result: no result of the scan" result EXIT_CODE= "$sim" SIMULATE_RESULT=passed SIMULATE_TEXT=fine

fi
case $part in all | simulate | compare | git-next)

# --- simulate.sh ------------------------------------------------------------

export BINARY=$binary
simulate() { env "$@" bash "$here/simulate.sh"; }
# The settings of this machine must not decide the result.
mkdir -p "$tmp/home" "$tmp/sim dir"
export HOME=$tmp/home GIT_CONFIG_GLOBAL=$tmp/home/none GIT_CONFIG_SYSTEM=$tmp/home/system
: >"$GIT_CONFIG_GLOBAL"
: >"$GIT_CONFIG_SYSTEM"
cd "$tmp/sim dir"
# Prints the defaults the command sees.
cat >defaults.sh <<'SH'
rm -rf r && git init -q r && cd r
echo "seen: $(git rev-parse --show-object-format) $(git rev-parse --show-ref-format) $(git symbolic-ref --short HEAD)"
SH
# passes_on WORD: a command that passes when WORD is among the defaults.
passes_on() { printf '. ./defaults.sh | tee out; echo x >>count; grep -q %s out' "$1"; }
;;
esac
if [ "$part" = all ] || [ "$part" = simulate ]; then

run 0 "simulate: all defaults" simulate INPUT_SIMULATE='. ./defaults.sh'
is "$(output exit-code)" 0 "exit code 0"
is "$(output result)" passed "passed"
has "$tmp/log" "seen: sha256 reftable main" "the command sees them"
has "$GITHUB_STEP_SUMMARY" "### git3-audit simulate: passed" "step summary"
has "$GITHUB_STEP_SUMMARY" ". ./defaults.sh" "summary has the command"
has "$GITHUB_STEP_SUMMARY" "new repositories use SHA-256" "summary has the defaults"
hasnt "$GITHUB_STEP_SUMMARY" "running:" "summary leaves out the test run"
run 0 "simulate: some defaults" simulate INPUT_SIMULATE='. ./defaults.sh' INPUT_SIMULATE_ONLY='sha256, main'
has "$tmp/log" "seen: sha256 files main" "only these"
run 0 "simulate: all but some" simulate INPUT_SIMULATE='. ./defaults.sh' INPUT_SIMULATE_WITHOUT=sha256
has "$tmp/log" "seen: sha1 reftable main" "all but this one"

# A script with several lines and quotes, like `run`.
run 0 "simulate: several lines" simulate INPUT_SIMULATE=$'cd ..\nprintf \'%s|\' "a  b" \'/c/d\' "$PWD"\necho'
has "$tmp/log" "a  b|/c/d|" "arguments are not changed"
run 0 "simulate: stops at the first error" simulate INPUT_SIMULATE=$'false | true\necho too far'
is "$(output exit-code)" 1 "exit code is passed on"
is "$(output result)" failed "failed"
is "$(grep -c '^too far' "$tmp/log")" 0 "the rest did not run"
has "$GITHUB_STEP_SUMMARY" "### git3-audit simulate: failed" "step summary"
run 0 "simulate: exit status of the command" simulate INPUT_SIMULATE='exit 125'
is "$(output exit-code)" 125 "125 of the command is not our own error"
run 0 "simulate: reads no input" simulate INPUT_SIMULATE='cat; echo end of input'
has "$tmp/log" "end of input" "nothing to read"

for bad_input in INPUT_SIMULATE_ONLY=sha512 INPUT_SIMULATE_WITHOUT=sha256,reftable,main,bare \
  INPUT_SIMULATE_GIT=none/git INPUT_SIMULATE_GIT=git-next INPUT_SIMULATE_GIT=--compare BINARY=; do
  run 2 "simulate: $bad_input" simulate INPUT_SIMULATE='touch ran' "$bad_input"
  is "$(output result)" "" "no result"
  is "$(find . -name ran)" "" "the command did not run"
done

fi
if [ "$part" = all ] || [ "$part" = compare ]; then

# Both outcomes that need a difference, and both that do not.
for c in sha:0:passed:"passes today and with" sha1:1:failed:"passes today and fails" \
  none:2:failed:"already fails today" sha256:3:passed:"fails today and passes"; do
  IFS=: read -r word code result text <<<"$c"
  rm -f count
  run 0 "simulate: compare, needs '$word'" simulate INPUT_SIMULATE="$(passes_on "$word")" INPUT_SIMULATE_COMPARE=true
  is "$(output exit-code)" "$code" "exit code $code"
  is "$(output result)" "$result" "$result"
  has "$GITHUB_STEP_SUMMARY" "$text" "says so"
  is "$(wc -l <count | tr -d ' ')" 2 "the command ran twice"
done

# Tokens, and files that change later steps.
# shellcheck disable=SC2016
leak='env >env.txt
echo "PATH=evil" >>"$GITHUB_ENV"; echo evil >>"$GITHUB_PATH"
echo "result=evil" >>"$GITHUB_OUTPUT"; echo evil >>"$GITHUB_STEP_SUMMARY"; exit 1'
run 0 "simulate: tokens in the environment" simulate INPUT_SIMULATE="$leak" GH_TOKEN=s3cret-1 GITHUB_TOKEN=s3cret-2 \
  ACTIONS_ID_TOKEN_REQUEST_TOKEN=s3cret-3 ACTIONS_ID_TOKEN_REQUEST_URL=s3cret-4 ACTIONS_RUNTIME_TOKEN=s3cret-5 \
  GH_ENTERPRISE_TOKEN=s3cret-6 GITHUB_ENTERPRISE_TOKEN=s3cret-7 \
  GITHUB_ENV="$tmp/real-env" GITHUB_PATH="$tmp/real-path" OTHER=kept
hasnt env.txt s3cret "the command gets none"
has env.txt OTHER=kept "the rest of the environment stays"
is "$(output result)" failed "it cannot set the result"
is "$(grep -c '^evil' "$GITHUB_STEP_SUMMARY")" 0 "it cannot write the summary"
is "$(find "$tmp" -maxdepth 1 -name 'real-*')" "" "it cannot change later steps"

run 0 "simulate: markup in the command" simulate INPUT_SIMULATE=$': \'</pre><img src=x> & `x` | @name\e[31m\'\n: \'::error::x\''
has "$GITHUB_STEP_SUMMARY" ": '&lt;/pre&gt;&lt;img src=x&gt; &amp; \`x\` | @name[31m'" "it is escaped in the summary"
is "$(grep -c '</pre>' "$GITHUB_STEP_SUMMARY")" 2 "no <pre> is closed early"
is "$(grep -c '^::' "$tmp/log")" 0 "no workflow command"
# shellcheck disable=SC2016
run 2 "simulate: shell code in an option" simulate INPUT_SIMULATE=true 'INPUT_SIMULATE_ONLY=$(touch ran);main'
is "$(find . -name ran)" "" "it did not run"

fi
if [ "$part" = all ] || [ "$part" = git-next ]; then

# --- git-next.sh ------------------------------------------------------------

# Stubs: an image with a Git that only tells its version, and a sudo that is
# refused.
mkdir -p "$tmp/image/git-next/bin"
# shellcheck disable=SC2016
printf '#!/bin/sh\n[ -z "$BAD_GLIBC" ] || exit 1\necho git version 2.98.0.rc1\n' >"$tmp/image/git-next/bin/git"
chmod +x "$tmp/image/git-next/bin/git"
cat >"$tmp/bin/docker" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$GH_LOG"
[ "$1" != "$DOCKER_FAIL" ] || { echo "docker: no" >&2; exit 1; }
case $1 in
  create) echo c0ffee ;;
  cp) cp -R "$IMAGE_DIR/git-next" "$3" ;;
esac
STUB
# shellcheck disable=SC2016
printf '#!/bin/sh\necho "sudo $*" >>"$GH_LOG"\nexit 1\n' >"$tmp/bin/sudo"
chmod +x "$tmp/bin/docker" "$tmp/bin/sudo"
export DOCKER_FAIL='' IMAGE_DIR=$tmp/image GIT3_AUDIT_TEST_OPT=$tmp/opt BAD_GLIBC=''
next() { env "$@" bash "$here/git-next.sh"; }

run 0 "git-next: installs" next
is "$(output git)" "$tmp/opt/git-next/bin/git" "names the program"
has "$GH_LOG" "pull --quiet $GIT_NEXT_IMAGE" "the image of lib.sh"
has "$GH_LOG" "rm c0ffee" "container removed"
hasnt "$GH_LOG" sudo "no sudo where it is not needed"
if [[ $GIT_NEXT_IMAGE =~ ^ghcr\.io/[a-z0-9/-]+:[0-9a-z.-]+@sha256:[0-9a-f]{64}$ ]]; then ok "  pinned by digest"; else bad "  pinned by digest"; fi
run 0 "git-next: a second time" next
is "$(output git)" "$tmp/opt/git-next/bin/git" "names the program"
echo changed >>"$tmp/opt/git-next/bin/git"
run 2 "git-next: another one is there" next
is "$(output git)" "" "it is not used"
has "$tmp/opt/git-next/bin/git" changed "and not overwritten"
for command in pull create cp; do
  run 2 "git-next: docker $command fails" next DOCKER_FAIL="$command" GIT3_AUDIT_TEST_OPT="$tmp/opt2"
  is "$(output git)" "" "no program"
  is "$(find "$tmp" -maxdepth 1 -name opt2)" "" "nothing installed"
done
run 2 "git-next: does not run here" next BAD_GLIBC=1 GIT3_AUDIT_TEST_OPT="$tmp/opt3"
has "$tmp/log" glibc "says why"
: >"$tmp/file"
run 2 "git-next: no right to write" next GIT3_AUDIT_TEST_OPT="$tmp/file/opt"
has "$GH_LOG" "sudo -n" "asks sudo without a password prompt"
is "$(output git)" "" "no program"

# The real one, if it is here.
real=${REAL_GIT_NEXT:-/opt/git-next/bin/git}
if [ -x "$real" ]; then
  gone='. ./defaults.sh; ! git whatchanged'
  run 0 "simulate: git-next" simulate INPUT_SIMULATE="$gone" INPUT_SIMULATE_GIT=git-next GIT_NEXT="$real"
  is "$(output result)" passed "passed"
  has "$tmp/log" "seen: sha256 reftable main" "the command sees the defaults"
  has "$GITHUB_STEP_SUMMARY" "git whatchanged is gone" "summary"
  run 0 "simulate: a Git by its path, compare" simulate INPUT_SIMULATE="$(passes_on sha1)" INPUT_SIMULATE_GIT="$real" INPUT_SIMULATE_COMPARE=true
  is "$(output exit-code)" 1 "Git 3.0 makes the difference"
else
  echo "skip  simulate: git-next (no $real)"
fi

fi

echo
echo "$passed passed, $failed failed"
[ "$failed" = 0 ]
