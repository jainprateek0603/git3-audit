#!/usr/bin/env bash
# G3401 fix: git log --raw --no-merges. All versions.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
assert_ok "log --raw --no-merges" git -C r log --raw --no-merges -1
assert_out_has ":100644 100644 "
