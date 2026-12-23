#!/usr/bin/env bash
# G3801 fixes: set the default format before the action runs `git init`.
. "$(dirname "$0")/../lib.sh"
sha1_repo remote
sha=$(git -C remote rev-parse HEAD)
fetch() { git -C "$1" fetch --no-tags --depth=1 "file://$W/remote" "+$sha:refs/remotes/origin/main"; }
GIT_DEFAULT_HASH=sha1 git init -q e
assert_ok "fetch with GIT_DEFAULT_HASH" fetch e
git config --global init.defaultObjectFormat sha1
git init -q c
assert_ok "fetch with the config" fetch c
