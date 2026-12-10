#!/usr/bin/env bash
# G3404 removed-grafts: status "announced". The premise is the announcement:
# Git warns that info/grafts support is deprecated and will be removed.
. "$(dirname "$0")/lib.sh"
unset GIT_ADVICE # the deprecation notice is printed as advice
fresh_repo r
git -C r rev-parse HEAD >r/.git/info/grafts
assert_ok "log with a grafts file" git -C r log --oneline -1
assert_out_has "info/grafts is deprecated"
