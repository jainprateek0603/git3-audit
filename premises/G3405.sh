#!/usr/bin/env bash
# G3405 removed-legacy-remote-dirs: $GIT_DIR/remotes/<name> is no longer read.
. "$(dirname "$0")/lib.sh"
requires_breaking_build
fresh_repo src
fresh_repo r
mkdir -p r/.git/remotes
printf 'URL: ../src\n' >r/.git/remotes/legacy
assert_fails "remote from .git/remotes" git -C r ls-remote legacy
mkdir -p r/.git/branches
echo ../src >r/.git/branches/legacy2
assert_fails "remote from .git/branches" git -C r ls-remote legacy2
