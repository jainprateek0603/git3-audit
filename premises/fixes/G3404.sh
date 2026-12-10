#!/usr/bin/env bash
# G3404 fix: replace --convert-graft-file (>= 2.18), replace --graft.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
commit r three
c=$(git -C r rev-parse HEAD~1)
root=$(git -C r rev-parse HEAD~2)
echo "$c" >r/.git/info/grafts # make HEAD~1 a root
assert_ok "convert-graft-file" git -C r replace --convert-graft-file
assert_absent r/.git/info/grafts
assert_eq "$(git -C r rev-list --count HEAD)" 2 "history cut at the converted graft"
git -C r replace -d "$c" >/dev/null
assert_eq "$(git -C r rev-list --count HEAD)" 3 "replacement removed"
assert_ok "replace --graft" git -C r replace --graft HEAD "$root" # skip HEAD~1
assert_eq "$(git -C r rev-list --count HEAD)" 2 "history via the new graft"
