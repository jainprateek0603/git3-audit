#!/usr/bin/env bash
# G3407 removed-prefer-symlink-refs: 3.0 no longer writes HEAD as a symlink.
. "$(dirname "$0")/lib.sh"
requires_breaking_build
ln -s target probe 2>/dev/null || true
[ -L probe ] || skip "no symlink support on this platform (premise needs real symlinks)"
git init -q --ref-format=files r # the setting only ever applied to the files backend
commit r one
git -C r -c core.preferSymlinkRefs=true checkout -q -b other
[ ! -L r/.git/HEAD ] || fail "HEAD was written as a symlink"
assert_eq "$(git -C r symbolic-ref --short HEAD)" other "symbolic-ref"
