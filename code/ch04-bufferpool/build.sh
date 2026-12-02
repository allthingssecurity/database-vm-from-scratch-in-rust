#!/bin/sh
# Build the platodb workspace and run its tests (chapter 4). The tests
# include two that must fail to compile (the pin guards' borrow rules).
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
