#!/usr/bin/env bash
# simulate-git: git-next. Take the Git with the 3.0 behaviour compiled in out of
# the published image and put it where it was built for, /opt/git-next. The
# image is named by its digest, so Docker verifies what it downloads; nothing
# in the image is run.
set -euo pipefail

# shellcheck source=action/lib.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/lib.sh"

command -v docker >/dev/null ||
  fail "simulate-git: git-next needs Docker to fetch the image, and it is not installed here; name a Git by its path instead"

work=$(mktemp -d "$RUNNER_TEMP/git3-audit-git-next.XXXXXXXX")
docker pull --quiet "$GIT_NEXT_IMAGE" || fail "cannot download $GIT_NEXT_IMAGE"
id=$(docker create "$GIT_NEXT_IMAGE" true) || fail "cannot open $GIT_NEXT_IMAGE"
copied=true
docker cp "$id:/opt/git-next" "$work/" || copied=false
docker rm "$id" >/dev/null || true
[ "$copied" = true ] || fail "cannot copy /opt/git-next out of $GIT_NEXT_IMAGE"

# Git looks for its helpers in the folder it was built for. The variable is
# only for action/test.sh and empty in action.yml.
opt=${GIT3_AUDIT_TEST_OPT:-/opt}
if [ -e "$opt/git-next" ]; then
  # From an earlier step, or not ours: use it only when it is the same.
  diff -r "$opt/git-next" "$work/git-next" >/dev/null ||
    fail "$opt/git-next exists and is not the Git of the image; remove it, or name a Git by its path"
else
  root=()
  if ! mkdir -p "$opt" 2>/dev/null || [ ! -w "$opt" ]; then
    root=(sudo -n)
  fi
  denied="cannot write $opt/git-next; this needs root or sudo without a password"
  ${root[@]+"${root[@]}"} mkdir -p "$opt" || fail "$denied"
  tar -C "$work" -cf - git-next |
    ${root[@]+"${root[@]}"} tar -C "$opt" --no-same-owner -xf - || fail "$denied"
fi

got=$("$opt/git-next/bin/git" version) ||
  fail "the git-next build does not run here; it needs glibc 2.38 or later, such as ubuntu-24.04"
echo "git-next: $got from $GIT_NEXT_IMAGE"
echo "git-next is free software under the GPL, version 2; licence and source: $opt/git-next/share/doc/git-next"
set_output git "$opt/git-next/bin/git"
