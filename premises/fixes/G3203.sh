#!/usr/bin/env bash
# G3203 fixes: compute well-known IDs instead of hard-coding them. All versions.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
cd r
tree=$(git hash-object -t tree /dev/null)
assert_eq "$(git mktree </dev/null)" "$tree" "hash-object empty tree"
blob=$(git hash-object -t blob /dev/null)
assert_eq "$(git hash-object -w --stdin </dev/null)" "$blob" "hash-object empty blob"
zero=$(git hash-object --stdin </dev/null | tr '0-9a-f' '0')
assert_eq "${#zero}" "$(oid_len .)" "null OID length matches the repo"
case $zero in *[!0]*) fail "null OID not all zeros" ;; esac
