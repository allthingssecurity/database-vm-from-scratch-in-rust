#!/bin/sh
# Build the platodb workspace and run its tests (chapter 9): the VM's
# conformance cases, the round trips (the chapter's programs and 2,000
# random ones), 10,000 damaged program files, the CLI's asm/run/disasm,
# and everything from the earlier chapters.
set -e
cd "$(dirname "$0")/../platodb"
cargo build --locked
cargo test --locked
