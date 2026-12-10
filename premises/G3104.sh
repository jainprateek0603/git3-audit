#!/usr/bin/env bash
# G3104 head-file-write: overwriting the HEAD stub does not move HEAD, silently.
. "$(dirname "$0")/lib.sh"
fresh_repo r
git -C r branch dev
before=$(git -C r symbolic-ref HEAD)
echo "ref: refs/heads/dev" >r/.git/HEAD
assert_eq "$(git -C r symbolic-ref HEAD)" "$before" "HEAD after overwriting the file"
