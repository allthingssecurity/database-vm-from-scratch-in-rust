#!/bin/sh
# Build the platodb workspace and run its tests (chapter 18): the
# linker that makes several requests one program, prepare_transaction,
# GRAPH_TABLE planned with the tables around it, walks among joins
# against the joins they stand for, a linked transaction's all or
# nothing, one snapshot while another connection commits, the
# conformance suite with its new cases, and everything from the earlier
# chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
