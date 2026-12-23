#!/usr/bin/env bash
# Download the git3-audit release for this runner and verify it: checksum
# first, then the build attestation. Nothing is unpacked or run before both
# pass, and there is no input that skips them.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=action/lib.sh
. "$here/lib.sh"

check_bool config-from-base "$INPUT_CONFIG_FROM_BASE"
check_bool inline-ignores "$INPUT_INLINE_IGNORES"
check_bool report-unused-ignores "$INPUT_REPORT_UNUSED_IGNORES"
check_bool deny-blanket-ignores "$INPUT_DENY_BLANKET_IGNORES"
check_bool sarif "$INPUT_SARIF"
check_bool simulate-compare "$INPUT_SIMULATE_COMPARE"
if [ -n "$INPUT_SIMULATE" ]; then
  # These events run with the secrets and the write token of the repository,
  # often on code from somebody else (threat T10).
  case $EVENT_NAME in
    pull_request_target | workflow_run | issue_comment)
      fail "input simulate is refused for the event $EVENT_NAME: it would run code from a pull request with access to the secrets of this repository. Use the event pull_request"
      ;;
    '') fail "input simulate: the event of this workflow is unknown" ;;
  esac
  [[ $INPUT_SIMULATE == *[![:space:]]* ]] || fail "input simulate holds no command"
  if [ -n "$INPUT_SIMULATE_ONLY" ] && [ -n "$INPUT_SIMULATE_WITHOUT" ]; then
    fail "the inputs simulate-only and simulate-without exclude each other"
  fi
  if [ -n "$INPUT_SIMULATE_GIT" ] && [ -n "$INPUT_SIMULATE_ONLY$INPUT_SIMULATE_WITHOUT" ]; then
    fail "simulate-only and simulate-without do not work with simulate-git, whose defaults are compiled in"
  fi
  if [ "$INPUT_SIMULATE_GIT" = git-next ] && [ "$RUNNER_OS/$RUNNER_ARCH" != Linux/X64 ]; then
    fail "simulate-git: git-next exists only for Linux X64, not for $RUNNER_OS $RUNNER_ARCH; leave simulate-git empty to simulate the defaults with the installed Git"
  fi
elif [ -n "$INPUT_SIMULATE_ONLY$INPUT_SIMULATE_WITHOUT$INPUT_SIMULATE_GIT" ] || [ "$INPUT_SIMULATE_COMPARE" = true ]; then
  fail "an input simulate-… is set, but simulate names no command"
fi

if [ -n "$INPUT_BINARY" ]; then
  [ -f "$INPUT_BINARY" ] || fail "input binary: no such file: $INPUT_BINARY"
  dir=$(cd "$(dirname "$INPUT_BINARY")" && pwd)
  set_output binary "$dir/$(basename "$INPUT_BINARY")"
  notice "running the binary from the input, nothing was downloaded or verified"
  exit 0
fi

version=${INPUT_VERSION#v}
if [ -z "$version" ]; then
  version=$(sed -n '/^version = "/{s/^version = "\(.*\)"$/\1/p;q;}' "$here/../Cargo.toml")
fi
# The version becomes part of a URL and of a Git ref.
# The pattern is in a variable, because bash 3.2 can stumble over its brackets.
pattern='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
[[ $version =~ $pattern ]] ||
  fail "input version must look like 0.1.0, not '$version'"

target=$(target_for "$RUNNER_OS" "$RUNNER_ARCH") ||
  fail "there is no git3-audit build for $RUNNER_OS $RUNNER_ARCH; build it and use the input binary"
name=git3-audit-$target
case $target in
  *-windows-*) archive=$name.zip bin=git3-audit.exe ;;
  *) archive=$name.tar.xz bin=$name/git3-audit ;;
esac

url=https://github.com/$REPO/releases/download/v$version
protocols='=https'
if [ -n "${GIT3_AUDIT_TEST_BASE_URL:-}" ]; then
  url=$GIT3_AUDIT_TEST_BASE_URL
  protocols='=file'
fi

work=$(mktemp -d "$RUNNER_TEMP/git3-audit.XXXXXXXX")
# Relative names from here on: tar takes the colon of `D:\…` for a host name.
cd "$work"

fetch() {
  curl --proto "$protocols" --proto-redir "$protocols" --tlsv1.2 \
    --fail --silent --show-error --location --max-redirs 5 \
    --retry 3 --connect-timeout 20 --max-time 300 \
    --output "$1" "$url/$1" || fail "cannot download $url/$1"
}
fetch "$archive"
fetch "$archive.sha256"

# One line: `<64 hex digits> *<file name>`.
read -r want file <"$archive.sha256" || [ -n "${want:-}" ] ||
  fail "$archive.sha256 is empty"
[[ $want =~ ^[0-9a-f]{64}$ && ${file#\*} == "$archive" ]] ||
  fail "$archive.sha256 is not a checksum of $archive"
have=$(sha256_of "$archive") || fail "cannot compute the checksum of $archive"
[ "$have" = "$want" ] ||
  fail "checksum of $archive is wrong: expected $want, got $have"
echo "checksum ok: $have"

# The checksum file comes from the same place as the archive. The attestation
# proves that our release workflow built the archive from this version's tag.
command -v gh >/dev/null ||
  fail "the GitHub CLI (gh) is needed to verify the attestation, and it is not installed on this runner"
gh attestation verify "$archive" \
  --hostname github.com \
  --repo "$REPO" \
  --signer-workflow "$SIGNER_WORKFLOW" \
  --source-ref "refs/tags/v$version" \
  --deny-self-hosted-runners ||
  fail "the attestation of $archive could not be verified; the binary was not run"

mkdir unpacked
case $archive in
  # The tar of Windows reads zip files; Git Bash often has no unzip.
  *.zip) "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$archive" -C unpacked ;;
  *) tar -xJf "$archive" -C unpacked ;;
esac || fail "cannot unpack $archive"
[ -f "unpacked/$bin" ] || fail "$archive does not contain $bin"

got=$("unpacked/$bin" --version) || fail "the downloaded binary does not run on this runner"
[ "$got" = "git3-audit $version" ] ||
  fail "the downloaded binary is '$got', not version $version"

echo "verified $archive, $got"
set_output binary "$work/unpacked/$bin"
