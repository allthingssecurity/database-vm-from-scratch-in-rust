#!/bin/sh
# Build the platodb workspace and run its tests (chapter 16): the json
# type and its binary encoding, the SQL/JSON path language, the item
# cursor and its four instructions, CREATE COLLECTION, JSON_VALUE,
# JSON_QUERY, JSON_EXISTS and JSON_TABLE, path indexes, the round trip
# of the SQL/JSON syntax, the conformance suite with its new cases, and
# everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
