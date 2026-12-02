#!/bin/sh
# Build the platodb workspace and run its tests (chapter 5): the B+tree's
# unit tests, the model test against BTreeMap (100,000 operations), the
# damaged-page test and the CLI tests.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
