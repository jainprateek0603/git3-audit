#!/usr/bin/env bash
# G3104 fixes: move HEAD with symbolic-ref / update-ref --no-deref.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
git -C r branch dev
assert_ok "symbolic-ref HEAD" git -C r symbolic-ref HEAD refs/heads/dev
assert_eq "$(git -C r symbolic-ref --short HEAD)" dev "HEAD moved"
oid=$(git -C r rev-parse HEAD~1)
assert_ok "update-ref --no-deref" git -C r update-ref --no-deref HEAD "$oid"
assert_eq "$(git -C r rev-parse HEAD)" "$oid" "detached HEAD"
