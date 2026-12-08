#!/bin/sh
# Build the platodb workspace and run its tests (chapter 22: with the
# server crate, platodb-server, and `platodb serve`).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build --locked
cargo test --locked
cargo build --locked --release -p platodb-cli
"$PWD/target/release/platodb" --help | grep -A2 'platodb serve'
