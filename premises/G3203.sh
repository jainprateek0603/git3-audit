#!/usr/bin/env bash
# G3203 sha1-well-known-oid: null OID, empty tree and empty blob differ.
. "$(dirname "$0")/lib.sh"
fresh_repo r
cd r
tree=$(git hash-object -t tree /dev/null)
blob=$(git hash-object -t blob /dev/null)
assert_ne "$tree" 4b825dc642cb6eb9a060e54bf8d69288fbee4904 "empty tree"
assert_ne "$blob" e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 "empty blob"
assert_eq "$tree" 6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321 "sha256 empty tree"
assert_eq "$blob" 473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813 "sha256 empty blob"
null=$(git hash-object --stdin </dev/null | tr '0-9a-f' '0')
assert_eq "${#null}" 64 "null OID length"
