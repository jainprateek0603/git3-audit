#!/usr/bin/env bash
# G3201/G3202 fixes: the suggested regexes accept this Git's object IDs.
. "$(dirname "$0")/../lib.sh"
fresh_repo r
oid=$(git -C r rev-parse HEAD)
echo "$oid" | grep -Eqx '[0-9a-f]{40}([0-9a-f]{24})?' || fail "ERE fix rejects $oid"
echo "$oid" | grep -qx '[0-9a-f]\{40\}\([0-9a-f]\{24\}\)\{0,1\}' || fail "BRE fix rejects $oid"
echo "${oid:0:7}" | grep -Eqx '[0-9a-f]{7,64}' || fail "{m,64} rejects short id"
assert_ok "ask git" git -C r rev-parse -q --verify "$oid^{object}"
