#!/usr/bin/env bash
# G3101 fixes: read refs through plumbing. All versions.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
b=$(branch_of r)
assert_ok "rev-parse -q --verify" git -C r rev-parse -q --verify "refs/heads/$b"
assert_ok "show-ref --verify --quiet" git -C r show-ref --verify --quiet "refs/heads/$b"
assert_eq "$(git -C r for-each-ref --format='%(refname)' refs/heads/)" "refs/heads/$b" "for-each-ref"
assert_eq "$(git -C r reflog show "$b" | wc -l | tr -d ' ')" 2 "reflog entries"
