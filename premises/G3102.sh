#!/usr/bin/env bash
# G3102 refs-file-write: writing ref files fails (refs/heads is a file) or is
# silently ignored (anything else).
. "$(dirname "$0")/lib.sh"
fresh_repo r
oid=$(git -C r rev-parse HEAD)
assert_fails "write below refs/heads" sh -c "echo $oid > r/.git/refs/heads/x"
mkdir -p r/.git/refs/tags
echo "$oid" >r/.git/refs/tags/v1
assert_fails "loose tag file is seen" git -C r rev-parse -q --verify refs/tags/v1
echo "$oid refs/heads/pk" >r/.git/packed-refs
assert_fails "packed-refs entry is seen" git -C r rev-parse -q --verify refs/heads/pk
