#!/usr/bin/env bash
# G3403 fix: name-rev --annotate-stdin (>= 2.36).
. "$(dirname "$0")/../lib.sh"
requires_git 2.36
fresh_repo r
oid=$(git -C r rev-parse HEAD)
out=$(echo "$oid" | git -C r name-rev --annotate-stdin)
assert_eq "$out" "$oid ($(branch_of r))" "annotate-stdin"
