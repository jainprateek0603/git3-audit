#!/usr/bin/env bash
# G3204 oid-length-literal-check: a full object ID is not 40 digits long.
. "$(dirname "$0")/lib.sh"
fresh_repo r
sha=$(git -C r rev-parse HEAD)
assert_ne "${#sha}" 40 "length of a full object ID"
assert_eq "${#sha}" 64 "length of a full object ID"
