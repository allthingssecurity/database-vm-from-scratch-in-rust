#!/bin/sh
# rustup + wasm32 target, wasm-bindgen-cli (timed: a mid-size cargo build),
# a trivial wasm-bindgen module, run from Node.
set -e
export PATH=$HOME/.cargo/bin:$HOME/node/bin:$PATH
if ! command -v rustup >/dev/null; then
  curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal >/dev/null 2>&1
fi
rustup target add wasm32-unknown-unknown 2>&1 | tail -1
rustc --version; cargo --version
echo "== cargo install wasm-bindgen-cli (timed, $(nproc) vCPU)"
/usr/bin/time -f "wasm-bindgen-cli build: %e s wall, %M KB max RSS" \
  cargo install -q --locked wasm-bindgen-cli 2>&1 | tail -2
wasm-bindgen --version
echo "== wasm-pack: $(cargo search wasm-pack --limit 1 2>/dev/null | head -1)"
cd ~/wasmhello
V=$(wasm-bindgen --version | cut -d' ' -f2)
sed -i "s/^wasm-bindgen = .*/wasm-bindgen = \"=$V\"/" Cargo.toml
/usr/bin/time -f "wasmhello release build: %e s" cargo build -q --release --target wasm32-unknown-unknown
wasm-bindgen --target nodejs --out-dir pkg target/wasm32-unknown-unknown/release/wasmhello.wasm
ls -l pkg/*.wasm
node -e 'const m=require("./pkg/wasmhello.js"); console.log("page_sum(4096 x 7) =", m.page_sum(new Uint8Array(4096).fill(7)))'
