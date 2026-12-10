#!/usr/bin/env bash
# G3702 fixes: pin sha1 at init before pushing to a SHA-1 remote.
. "$(dirname "$0")/../lib.sh"
sha1_repo target.git --bare
git -c init.defaultObjectFormat=sha1 init -q site
commit site deploy
assert_ok "push after -c pin" git -C site push -q -f ../target.git HEAD:gh-pages
if [ "$(git_version_num)" -ge 2027000 ]; then
  git init -q --object-format=sha1 s2
  commit s2 deploy
  assert_ok "push after --object-format pin" git -C s2 push -q -f ../target.git HEAD:gh-pages2
fi
