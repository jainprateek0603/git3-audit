# Shared by the scripts of the GitHub Action. Must run on bash 3.2 (macOS).
# shellcheck shell=bash

# Where releases come from and which workflow must have signed them.
export REPO=jainprateek0603/git3-audit
export SIGNER_WORKFLOW=$REPO/.github/workflows/release.yml

# Escape a value for a workflow command, so that it cannot start another one.
escape() {
  local s=$1
  s=${s//'%'/%25}
  s=${s//$'\r'/%0D}
  s=${s//$'\n'/%0A}
  printf '%s' "$s"
}

# On stderr (the runner reads it too), so that `$(…)` does not swallow it.
fail() {
  printf '::error title=git3-audit::%s\n' "$(escape "$1")" >&2
  exit 2
}

notice() {
  printf '::notice title=git3-audit::%s\n' "$(escape "$1")"
}

# check_bool NAME VALUE: anything but true or false is an error, because a
# misspelt value would otherwise turn a check off without a word.
check_bool() {
  case $2 in
    true | false) ;;
    *) fail "input $1 must be true or false, not '$2'" ;;
  esac
}

# set_output NAME VALUE
set_output() {
  case $2 in
    *$'\n'* | *$'\r'*) fail "the value of $1 contains a line break" ;;
  esac
  printf '%s=%s\n' "$1" "$2" >>"$GITHUB_OUTPUT"
}

# target_for RUNNER_OS RUNNER_ARCH: name of the release build. Linux x64 uses
# the static build: it also runs on Alpine and on systems with an old glibc.
target_for() {
  case $1/$2 in
    Linux/X64) echo x86_64-unknown-linux-musl ;;
    Linux/ARM64) echo aarch64-unknown-linux-gnu ;;
    macOS/X64) echo x86_64-apple-darwin ;;
    macOS/ARM64) echo aarch64-apple-darwin ;;
    # Windows on ARM runs x64 programs.
    Windows/X64 | Windows/ARM64) echo x86_64-pc-windows-msvc ;;
    *) return 1 ;;
  esac
}

# Reads stdin, so that no file name can change the output format.
sha256_of() {
  local out
  if command -v sha256sum >/dev/null; then
    out=$(sha256sum <"$1") || return 1
  else
    out=$(shasum -a 256 <"$1") || return 1
  fi
  printf '%s' "${out%% *}"
}
