#!/bin/sh
# Build the platodb workspace and run its tests (chapter 6): the WAL's
# unit tests, the conformance vector of a WAL's bytes, the crash test on
# the fault-injecting Vfs (100 rounds of three crashes), and everything
# from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
