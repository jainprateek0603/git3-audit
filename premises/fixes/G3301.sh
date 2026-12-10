#!/usr/bin/env bash
# G3301 fixes: pin the branch. -c is portable (ignored before 2.28, where the
# default is already master); -b needs 2.28.
. "$(dirname "$0")/../lib.sh"
git -c init.defaultBranch=master init -q a
assert_eq "$(branch_of a)" master "-c init.defaultBranch=master"
b=$(branch_of a)
commit a one
assert_ok "use detected branch" git -C a rev-parse -q --verify "refs/heads/$b"
requires_git 2.28
git init -q -b master c
assert_eq "$(branch_of c)" master "init -b master"
