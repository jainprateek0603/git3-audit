#!/usr/bin/env bash
# G3406 fix: a fixed comment character. All versions.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
git -C r config core.commentChar ';'
assert_ok "commit with commentChar ;" git -C r commit -q --allow-empty -m x
