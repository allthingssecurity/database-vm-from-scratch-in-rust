#!/bin/sh
# Build the platodb workspace and run its tests (chapter 23: with the JIT
# crate, platodb-jit, whose tests run every suite program and 500 random
# programs interpreted and compiled), then the command line and the
# suite with the JIT (--features jit).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build --locked
cargo test --locked
cargo build --locked --release -p platodb-cli -p platodb-conformance \
  --features jit
"$PWD/target/release/platodb" --version
