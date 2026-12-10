#!/usr/bin/env bash
# G3403 removed-name-rev-stdin: --stdin is rejected; --annotate-stdin works.
. "$(dirname "$0")/lib.sh"
requires_breaking_build
fresh_repo r
oid=$(git -C r rev-parse HEAD)
assert_fails "name-rev --stdin" sh -c "echo $oid | \"\$GIT\" -C r name-rev --stdin"
assert_ok "name-rev --annotate-stdin" sh -c "echo $oid | \"\$GIT\" -C r name-rev --annotate-stdin"
