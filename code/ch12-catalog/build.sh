#!/bin/sh
# Build the platodb workspace and run its tests (chapter 12): the
# catalog, the key-value front end, the library API, the conformance
# suite with its kv/ scripts, and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
