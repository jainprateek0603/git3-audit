#!/usr/bin/env bash
# G3207 fix: git hash-object follows the format of the repository.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
id=$(echo content | git -C r hash-object -w --stdin)
assert_eq "${#id}" "$(oid_len r)" "length"
assert_ok "the object exists" git -C r cat-file -e "$id"
assert_ok "with a type" git -C r hash-object -t tree --stdin
