#!/usr/bin/env bash
# G3701 fixes: clone; or pin sha1 at init (-c portable, flag >= 2.27);
# or detect with ls-remote --show-object-format (>= 2.98).
. "$(dirname "$0")/../lib.sh"
sha1_repo remote
assert_ok "clone" git clone -q --depth 1 "file://$PWD/remote" c
git -c init.defaultObjectFormat=sha1 init -q p
assert_ok "fetch after -c pin" git -C p fetch -q ../remote
if [ "$(git_version_num)" -ge 2027000 ]; then
  git init -q --object-format=sha1 f
  assert_ok "fetch after --object-format pin" git -C f fetch -q ../remote
fi
requires_git 2.98
fmt=$(git ls-remote --show-object-format ../remote | sed -n 's/^object-format: //p')
assert_eq "$fmt" sha1 "ls-remote --show-object-format"
git init -q --object-format="$fmt" d
assert_ok "fetch after detected pin" git -C d fetch -q ../remote
