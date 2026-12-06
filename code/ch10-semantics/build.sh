#!/bin/sh
# Build the platodb workspace and run its tests (chapter 10): the
# conformance suite (crate platodb-conformance), the VM's tests with the
# new instructions, and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
