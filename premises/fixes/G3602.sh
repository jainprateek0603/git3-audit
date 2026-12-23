#!/usr/bin/env bash
# G3602 fixes: name the repository, by option or environment.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
git clone -q --bare r x.git
assert_ok "--git-dir" git --git-dir=x.git log
assert_ok "GIT_DIR" env GIT_DIR=x.git "$GIT" log
tmp=$W/t
mkdir "$tmp"
git init -q --bare "$tmp/x.git"
assert_ok "created in the test" git --git-dir="$tmp/x.git" rev-parse --git-dir
