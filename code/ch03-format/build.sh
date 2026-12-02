#!/bin/sh
# Build the platodb workspace and run its tests (chapter 3).
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
