#!/bin/sh
# Build the platodb workspace and run its tests (chapter 20), then build
# the two WebAssembly modules the browser pages load into web/pkg/:
# platodb.wasm (the database, for worker.js) and platodb-suite.wasm (the
# same with the conformance suite, for suite.html).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build --locked
cargo test --locked
mkdir -p "$HERE/web/pkg"
for f in "" suite; do
  cargo build --locked --target wasm32-unknown-unknown --profile web \
    -p platodb-web ${f:+--features $f}
  cp target/wasm32-unknown-unknown/web/platodb_web.wasm \
    "$HERE/web/pkg/platodb${f:+-$f}.wasm"
done
wc -c "$HERE/web/pkg/platodb.wasm" "$HERE/web/pkg/platodb-suite.wasm"
