#!/bin/sh
# Build the platodb workspace and run its tests (chapter 19): chunk
# encodings and their damage, a column copy against its keyspace (groups
# that split and shrink), the column cursor and the verifier's rules
# for it, queries read from a copy against the same queries read from
# the rows, the layout statements and the policy, every SQL case of the
# conformance suite run again with a copy on every table, the suite
# with its new cases, and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
