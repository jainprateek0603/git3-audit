#!/usr/bin/env bash
# G3204 fix: the repository says which format it uses.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
sha=$(git -C r rev-parse HEAD)
case $(git -C r rev-parse --show-object-format) in
  sha1) want=40 ;;
  sha256) want=64 ;;
  *) fail "unknown object format" ;;
esac
assert_eq "${#sha}" "$want" "length for the format"
