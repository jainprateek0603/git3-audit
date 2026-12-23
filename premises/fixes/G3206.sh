#!/usr/bin/env bash
# G3206 fixes: take the whole field; do not cut the loose object path.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
sha=$(git -C r rev-parse HEAD)
assert_eq "$(git ls-remote ./r HEAD | cut -f1)" "$sha" "cut -f1"
assert_eq "$(git ls-remote ./r HEAD | awk '{print $1}')" "$sha" "awk"
assert_eq "$(git -C r rev-list --parents -1 HEAD | cut -d' ' -f1)" "$sha" "cut -d' ' -f1"
assert_file "r/.git/objects/${sha:0:2}/${sha:2}"
assert_eq "$(git -C r cat-file -t "$sha")" commit "cat-file"
