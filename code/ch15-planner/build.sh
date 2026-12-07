#!/bin/sh
# Build the platodb workspace and run its tests (chapter 15): joins (nested
# loop, index nested loop, hash join with its batches), ANALYZE and
# platodb_stat, the planner, EXPLAIN QUERY PLAN and EXPLAIN ANALYZE, the
# test that every join method gives the same rows, the conformance suite
# with its new cases, and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
