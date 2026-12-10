#!/usr/bin/env bash
# G3201 oid-regex-sha1-only (and G3202): object IDs are 64 hex chars.
. "$(dirname "$0")/lib.sh"
fresh_repo r
assert_eq "$(git -C r rev-parse --show-object-format)" sha256 "default object format"
assert_eq "$(oid_len r)" 64 "full object ID length"
git -C r rev-parse HEAD | grep -Eqx '[0-9a-f]{64}' || fail "HEAD is not 64 lowercase hex"
