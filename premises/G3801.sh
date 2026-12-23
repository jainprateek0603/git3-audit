#!/usr/bin/env bash
# G3801 actions-checkout-default-hash: what actions/checkout v7.0.1 runs for a
# SHA-1 repository: init without a format, remote add, fetch of one commit.
# The real action was run on git-next: docs/upstream/actions-checkout-issue.md.
. "$(dirname "$0")/lib.sh"
sha1_repo remote
sha=$(git -C remote rev-parse HEAD)
git init -q work
git -C work remote add origin "file://$PWD/remote"
assert_fails "fetch the commit" git -C work -c protocol.version=2 fetch --no-tags --prune \
  --no-recurse-submodules --depth=1 origin "+$sha:refs/remotes/origin/main"
assert_fails "fetch the branch" git -C work fetch --depth=1 origin "+HEAD:refs/remotes/origin/main"
assert_out_has "mismatched algorithms"
