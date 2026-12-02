#!/bin/sh
# Build the platodb workspace and run its tests (chapter 8): the sync
# tests (a failed sync stops the pager, a retried sync lies, a new file
# needs its directory synced, and 300 rounds of failed syncs, reopenings
# and crashes) and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
