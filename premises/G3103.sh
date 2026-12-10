#!/usr/bin/env bash
# G3103 head-file-read: .git/HEAD is a stub; the real HEAD is in reftable.
. "$(dirname "$0")/lib.sh"
fresh_repo r
assert_eq "$(cat r/.git/HEAD)" "ref: refs/heads/.invalid" "HEAD file content"
assert_eq "$(git -C r symbolic-ref --short HEAD)" main "symbolic-ref"
assert_file r/.git/HEAD # existence checks keep working (rule stays silent on them)
