#!/bin/sh
# Build the platodb workspace and run its tests (chapter 11): the
# verifier's tests, stored programs through the command line, the
# conformance suite with its verifier cases, and everything from the
# earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
