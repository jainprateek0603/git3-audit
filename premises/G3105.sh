#!/usr/bin/env bash
# G3105 pseudoref-file-access: the six pseudorefs live in reftable, not files.
# FETCH_HEAD and MERGE_HEAD stay files (the rule is silent on them).
. "$(dirname "$0")/lib.sh"
fresh_repo r
main=$(branch_of r)
git -C r checkout -q -b side HEAD~1 && commit r side && git -C r checkout -q "$main"
commit r three # main: one two three; side: one side (conflicts with main)

in_ref_store() { # NAME: resolvable through git, no file
  assert_ok "$1 resolves" git -C r rev-parse -q --verify "$1"
  assert_absent "r/.git/$1"
}

git -C r reset -q --hard HEAD~1 && in_ref_store ORIG_HEAD && git -C r reset -q --hard ORIG_HEAD
git -C r cherry-pick side >/dev/null 2>&1 || true; in_ref_store CHERRY_PICK_HEAD; git -C r cherry-pick --abort
git -C r revert --no-edit HEAD~1 >/dev/null 2>&1 || true
in_ref_store REVERT_HEAD; git -C r revert --abort
git -C r checkout -q side; git -C r rebase "$main" >/dev/null 2>&1 || true
in_ref_store REBASE_HEAD; git -C r rebase --abort; git -C r checkout -q "$main"
git -C r merge side >/dev/null 2>&1 || true
in_ref_store AUTO_MERGE
assert_file r/.git/MERGE_HEAD
git -C r merge --abort
git -C r bisect start HEAD HEAD~2 >/dev/null 2>&1
in_ref_store BISECT_EXPECTED_REV
git -C r bisect reset >/dev/null 2>&1
git -C r fetch -q . "$main"
assert_file r/.git/FETCH_HEAD
