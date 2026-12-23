#!/usr/bin/env bash
# G3207 sha1-object-hashing: SHA-1 over a blob header is not the object ID.
. "$(dirname "$0")/lib.sh"
fresh_repo r
echo content >c
sha1() { if command -v sha1sum >/dev/null; then sha1sum; else shasum; fi; }
own=$({ printf 'blob %d\0' "$(wc -c <c)"; cat c; } | sha1 | cut -d' ' -f1)
id=$(git -C r hash-object ../c 2>/dev/null || git -C r hash-object --stdin <c)
assert_eq "$own" d95f3ad14dee633a758d2e331151e950dd13e4ed "SHA-1 of the object"
assert_ne "$own" "$id" "object ID"
assert_fails "SHA-1 ID in a SHA-256 repository" git -C r cat-file -e "$own"
