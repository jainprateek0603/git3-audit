#!/usr/bin/env bash
# G3105 fixes: test pseudoref state with rev-parse. All versions.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
assert_fails "no CHERRY_PICK_HEAD" git -C r rev-parse -q --verify CHERRY_PICK_HEAD
git -C r reset -q --hard HEAD~1
assert_ok "ORIG_HEAD after reset" git -C r rev-parse -q --verify ORIG_HEAD
