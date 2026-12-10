#!/usr/bin/env bash
# G3102 fixes: write refs through plumbing. All versions.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
oid=$(git -C r rev-parse HEAD)
assert_ok "update-ref create" git -C r update-ref refs/heads/x "$oid"
assert_eq "$(git -C r rev-parse refs/heads/x)" "$oid" "created ref"
assert_ok "branch -m" git -C r branch -m x y
assert_ok "renamed" git -C r rev-parse -q --verify refs/heads/y
assert_ok "update-ref -d" git -C r update-ref -d refs/heads/y
assert_fails "deleted" git -C r rev-parse -q --verify refs/heads/y
printf 'create refs/tags/a %s\ncreate refs/tags/b %s\n' "$oid" "$oid" | git -C r update-ref --stdin
assert_eq "$(git -C r tag | tr '\n' ' ')" "a b " "update-ref --stdin"
