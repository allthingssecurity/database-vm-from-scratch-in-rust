#!/bin/sh
# Build the platodb workspace and run its tests (chapter 2).
# The first cargo command in code/platodb installs the toolchain that
# rust-toolchain.toml names, if rustup does not have it yet.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
