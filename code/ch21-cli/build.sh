#!/bin/sh
# Build the platodb workspace and run its tests (chapter 21), then the C
# library: libplatodb.a (static) and the shared library (libplatodb.so on
# Linux, libplatodb.dylib on macOS) with the feature `capi`, and check
# that include/platodb.h is what cbindgen writes from platodb/src/capi.rs
# (when cbindgen 0.29.4 is installed: cargo install cbindgen --version
# 0.29.4 --locked).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build --locked
cargo test --locked
cargo test --locked -p platodb --features capi --lib capi
cargo rustc --locked --release -p platodb --features capi --lib \
  --crate-type cdylib,staticlib
ls -l target/release/libplatodb.*
if command -v cbindgen >/dev/null; then
  cd platodb
  cbindgen --config cbindgen.toml --output target-platodb.h src/capi.rs
  if cmp -s target-platodb.h include/platodb.h; then
    echo "include/platodb.h: what cbindgen writes"
  else
    echo "include/platodb.h differs from cbindgen's output:"
    diff include/platodb.h target-platodb.h || true
    rm -f target-platodb.h
    exit 1
  fi
  rm -f target-platodb.h
fi
