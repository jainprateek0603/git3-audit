#!/usr/bin/env bash
# G3602 embedded-bare-repo: a bare repository inside a work tree is refused
# when a command only runs in it; named or cloned it works.
. "$(dirname "$0")/lib.sh"
fresh_repo r
mkdir r/tests
git clone -q --bare r r/tests/x.git
assert_fails "log inside the bare repository" git -C r/tests/x.git log
assert_out_has "cannot use bare repository"
assert_ok "--git-dir" git --git-dir=r/tests/x.git log
assert_ok "clone from its path" git clone -q r/tests/x.git c
