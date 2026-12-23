#!/usr/bin/env bash
# G3205 oid-fixed-width-storage: an ID needs 64 characters or 32 bytes.
. "$(dirname "$0")/lib.sh"
fresh_repo r
sha=$(git -C r rev-parse HEAD)
bytes=$(printf '%b' "$(printf %s "$sha" | sed 's/../\\x&/g')" | wc -c | tr -d ' ')
[ "${#sha}" -gt 40 ] || fail "the ID fits in 40 characters"
assert_eq "$bytes" 32 "raw object ID"
