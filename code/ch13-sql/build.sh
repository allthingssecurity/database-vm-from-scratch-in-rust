#!/bin/sh
# Build the platodb workspace and run its tests (chapter 13): the SQL
# front end (lexer, parser, binder, code generator, the parser's round
# trip), the streaming step, the conformance suite with its sql/ cases,
# and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
