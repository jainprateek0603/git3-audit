#!/usr/bin/env bash
# G3206 oid-fixed-width-slice: 40 digits of an ID are only an abbreviation,
# and 38 digits are not the name of a loose object.
. "$(dirname "$0")/lib.sh"
fresh_repo r
sha=$(git -C r rev-parse HEAD)
cut=$(git -C r rev-parse HEAD | cut -c1-40)
assert_ne "$cut" "$sha" "ID cut to 40 digits"
assert_fails "update-index needs the full ID" git -C r update-index --add --cacheinfo "100644,$cut,x"
assert_absent "r/.git/objects/${sha:0:2}/${sha:2:38}"
assert_file "r/.git/objects/${sha:0:2}/${sha:2}"
