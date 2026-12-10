#!/usr/bin/env bash
# G3701 init-then-fetch-hash-mismatch: a fresh unpinned repo cannot fetch from
# a SHA-1 remote. clone still works (it adopts the remote's format).
. "$(dirname "$0")/lib.sh"
sha1_repo remote
git init -q a
git -C a remote add origin ../remote
assert_fails "fetch from sha1 remote" git -C a fetch origin
assert_out_has "mismatched algorithms"
assert_ok "clone sha1 remote" git clone -q remote c
assert_eq "$(git -C c rev-parse --show-object-format)" sha1 "clone adopts the remote's format"
