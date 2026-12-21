#!/usr/bin/env bash
# G3403 fixes: feature detection (all versions), name-rev --annotate-stdin (>= 2.36).
. "$(dirname "$0")/../lib.sh"
fresh_repo r
oid=$(git -C r rev-parse HEAD)
case $(git name-rev -h 2>&1) in *annotate-stdin*) opt=--annotate-stdin ;; *) opt=--stdin ;; esac
out=$(echo "$oid" | git -C r name-rev "$opt")
assert_eq "$out" "$oid ($(branch_of r))" "detected $opt"
requires_git 2.36
out=$(echo "$oid" | git -C r name-rev --annotate-stdin)
assert_eq "$out" "$oid ($(branch_of r))" "annotate-stdin"
