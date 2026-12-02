#!/bin/sh
# Build the platodb workspace and run its tests (chapter 7): the
# transaction tests (two connections on one file in one thread, then
# threads that transfer and increment), the Hermitage tests as separate
# processes, and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
