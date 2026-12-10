#!/usr/bin/env bash
# Run once before sim mode: the injected 3.0 defaults must take effect.
. "$(dirname "$0")/lib.sh"
git init -q r
assert_eq "$(git -C r rev-parse --show-object-format)" sha256 "sim: object format"
assert_eq "$(git -C r rev-parse --show-ref-format 2>/dev/null)" reftable "sim: ref format"
assert_eq "$(git -C r symbolic-ref --short HEAD)" main "sim: initial branch"
git init -q --bare b.git
assert_fails "sim: safe.bareRepository=explicit" git -C b.git rev-parse --git-dir
