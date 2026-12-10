#!/usr/bin/env bash
# G3702 init-then-push-hash-mismatch: a fresh unpinned repo cannot push to a
# SHA-1 remote (the gh-pages deploy idiom).
. "$(dirname "$0")/lib.sh"
sha1_repo target.git --bare
git init -q site
commit site deploy
assert_fails "push to sha1 remote" git -C site push -f ../target.git HEAD:gh-pages
