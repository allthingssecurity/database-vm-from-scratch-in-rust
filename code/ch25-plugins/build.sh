#!/bin/sh
# Build the platodb workspace and run its tests (chapter 25: with the
# plugin crate, platodb-plugin, whose tests load hand-made modules that
# misbehave), then the command line with plugins and the JIT, and the
# example plugins as WebAssembly modules (wasm32-unknown-unknown).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build --locked
cargo test --locked
cargo build --locked --release -p platodb-cli -p platodb-conformance \
  --features platodb-cli/plugin,jit
"$PWD/target/release/platodb" --version
cd "$HERE/plugins"
cargo build --locked --release --target wasm32-unknown-unknown
