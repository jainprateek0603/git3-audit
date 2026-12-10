#!/usr/bin/env bash
# G3101 refs-file-read: under reftable, loose refs, packed-refs and logs/ are
# not where refs live; ref plumbing still answers.
. "$(dirname "$0")/lib.sh"
fresh_repo r
b=$(branch_of r)
assert_eq "$(git -C r rev-parse --show-ref-format)" reftable "default ref format"
assert_not_dir r/.git/refs/heads
assert_absent r/.git/packed-refs
assert_absent r/.git/logs
assert_dir r/.git/reftable
assert_ok "rev-parse --verify refs/heads/$b" git -C r rev-parse -q --verify "refs/heads/$b"
assert_ok "reflog through git" git -C r log -g -1 --format=%H "$b"
