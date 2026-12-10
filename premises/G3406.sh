#!/usr/bin/env bash
# G3406 removed-comment-char-auto: core.commentChar=auto is an error in 3.0.
. "$(dirname "$0")/lib.sh"
requires_breaking_build
fresh_repo r
assert_fails "commentChar=auto" git -C r -c core.commentChar=auto commit --allow-empty -m x
assert_fails "commentString=auto" git -C r -c core.commentString=auto commit --allow-empty -m x
