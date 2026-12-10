#!/usr/bin/env bash
# G3401 removed-whatchanged: gone in 3.0, even with --i-still-use-this.
. "$(dirname "$0")/lib.sh"
requires_breaking_build
fresh_repo r
assert_fails "whatchanged" git -C r whatchanged -1
assert_fails "whatchanged --i-still-use-this" git -C r whatchanged --i-still-use-this -1
