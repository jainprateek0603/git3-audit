#!/usr/bin/env bash
# G3601 bare-repo-implicit-discovery: commands run inside a bare repo are
# refused unless the repo is named explicitly.
. "$(dirname "$0")/lib.sh"
sha1_repo src
git init -q --bare b.git
assert_fails "git -C bare.git" git -C b.git rev-parse --git-dir
assert_out_has "safe.bareRepository"
assert_fails "cd bare.git && git" sh -c 'cd b.git && "$GIT" rev-parse --git-dir'
assert_ok "--git-dir" git --git-dir=b.git rev-parse --is-bare-repository
assert_ok "GIT_DIR" env GIT_DIR=b.git "$GIT" rev-parse --is-bare-repository
assert_ok "--bare from inside" sh -c 'cd b.git && "$GIT" --bare rev-parse --git-dir'
# Commands that do not discover a repo stay silent.
assert_ok "init from inside" sh -c 'cd b.git && "$GIT" init -q ../n'
assert_ok "clone from inside" sh -c 'cd b.git && "$GIT" clone -q ../src ../c'
assert_ok "ls-remote from inside" sh -c 'cd b.git && "$GIT" ls-remote ../src'
