#!/usr/bin/env bash
# G3601 fixes: name the bare repo explicitly. All versions.
. "$(dirname "$0")/../lib.sh"
git init -q --bare b.git
assert_eq "$(git --git-dir=b.git rev-parse --is-bare-repository)" true "--git-dir"
assert_eq "$(GIT_DIR=b.git "$GIT" rev-parse --is-bare-repository)" true "GIT_DIR"
assert_ok "-c safe.bareRepository=all -C" git -c safe.bareRepository=all -C b.git rev-parse --git-dir
