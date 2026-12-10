#!/usr/bin/env bash
# G3402 removed-pack-redundant: gone in 3.0, even with --i-still-use-this.
. "$(dirname "$0")/lib.sh"
requires_breaking_build
fresh_repo r
git -C r repack -q && commit r three && git -C r repack -q # packs to inspect, so
# the command itself would succeed on a Git that still has it
assert_fails "pack-redundant" git -C r pack-redundant --all
assert_fails "pack-redundant --i-still-use-this" git -C r pack-redundant --i-still-use-this --all
