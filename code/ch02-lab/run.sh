#!/bin/sh
# Chapter 2: show the toolchain, then run platodb natively and, when
# wasmtime is installed, as a wasm32-wasip2 program.
set -e
cd "$(dirname "$0")/../platodb"
echo "== toolchain"
rustc --version
cargo --version
rustup target list --installed
echo "== platodb --version"
cargo run -q --locked -p platodb-cli -- --version
echo "== platodb --help"
cargo run -q --locked -p platodb-cli -- --help
echo "== an argument platodb does not know"
cargo run -q --locked -p platodb-cli -- --frobnicate || echo "exit status $?"
echo "== platodb --version, built for wasm32-wasip2, run by wasmtime"
if command -v wasmtime >/dev/null 2>&1; then
  cargo build -q --locked -p platodb-cli --target wasm32-wasip2
  wasmtime --version
  wasmtime run target/wasm32-wasip2/debug/platodb.wasm --version
else
  echo "wasmtime is not installed: skipped (chapter 2, section 2.3)"
fi
