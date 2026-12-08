#!/bin/sh
# Build the platodb workspace and run its tests (chapter 17): the
# intrinsic expand and its reference program, CREATE PROPERTY GRAPH and
# CREATE GRAPH, GRAPH_TABLE with fixed and quantified path patterns,
# patterns against the joins they stand for, the round trip of the
# SQL/PGQ syntax, the conformance suite with its new cases, and
# everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
