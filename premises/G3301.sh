#!/usr/bin/env bash
# G3301 master-after-unpinned-init: the first branch is main, master is absent.
. "$(dirname "$0")/lib.sh"
fresh_repo r
assert_eq "$(branch_of r)" main "initial branch"
assert_fails "refs/heads/master exists" git -C r rev-parse -q --verify refs/heads/master
