#!/usr/bin/env bash
# G3103 fixes: branch via symbolic-ref (all versions), commit via rev-parse.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
git -C r checkout -q -b feature
assert_eq "$(git -C r symbolic-ref -q --short HEAD)" feature "symbolic-ref --short"
git -C r checkout -q --detach
assert_fails "symbolic-ref when detached" git -C r symbolic-ref -q --short HEAD
len=$(oid_len r)
[ "$len" = 40 ] || [ "$len" = 64 ] || fail "rev-parse HEAD length $len"
