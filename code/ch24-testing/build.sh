#!/bin/sh
# Build the platodb workspace and run its tests (chapter 24: with the
# property tests of tests/props.rs and every input in fuzz/regress/
# replayed by tests/fuzzed.rs), then the release builds run.sh uses.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build --locked
cargo test --locked
cargo build --locked --release -p platodb-cli -p platodb-conformance \
  --features jit
cargo build --locked --release -p platodb-conformance --example versus \
  --example seeds
"$PWD/target/release/platodb" --version
