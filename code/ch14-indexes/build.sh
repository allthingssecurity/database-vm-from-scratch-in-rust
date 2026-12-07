#!/bin/sh
# Build the platodb workspace and run its tests (chapter 14): indexes and
# their upkeep, index_seek and its reference program, UPDATE, DELETE and
# constraints, the sorter with its spill, ORDER BY, LIMIT, GROUP BY and
# aggregates, the conformance suite with its new cases, and everything
# from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
