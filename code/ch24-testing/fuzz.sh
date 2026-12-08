#!/bin/sh
# Chapter 24: coverage-guided fuzzing of five targets with cargo-fuzz and
# libFuzzer, each for FUZZ_SECONDS (default 600) on JOBS processes (default
# 4). Linux with the nightly compiler (cargo-fuzz needs it):
#   rustup toolchain install nightly --profile minimal
#   cargo +nightly install cargo-fuzz --version 0.13.2 --locked
# The seeds come from the conformance suite (examples/seeds.rs); the
# corpora grow in WORK (default work/ here), outside the repository.
# Inputs that break a promise land in WORK/artifacts/TARGET/; copy each
# into ../platodb/fuzz/regress/TARGET/ once fixed, so cargo test keeps it.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
WORK=${WORK:-$HERE/work}
SECONDS_EACH=${FUZZ_SECONDS:-600}
JOBS=${JOBS:-4}
TARGETS=${TARGETS:-"format program asm file sql"}
mkdir -p "$WORK"
cargo build -q --locked --release -p platodb-conformance --example seeds
[ -d "$WORK/seeds" ] || target/release/examples/seeds "$WORK/seeds"
cargo +nightly fuzz build -O
rustc +nightly --version
for t in $TARGETS; do
  mkdir -p "$WORK/corpus/$t" "$WORK/artifacts/$t"
  # A file input holds whole pages: room for 30 of them.
  MAXLEN=65536; [ "$t" = file ] && MAXLEN=131072
  echo "== $t: $SECONDS_EACH seconds, $JOBS jobs"
  # -fork keeps going after a crash and gathers every one it finds.
  fuzz/target/x86_64-unknown-linux-gnu/release/"$t" \
    -fork="$JOBS" -ignore_crashes=1 -max_total_time="$SECONDS_EACH" \
    -max_len=$MAXLEN -timeout=10 -rss_limit_mb=2048 \
    -artifact_prefix="$WORK/artifacts/$t/" \
    "$WORK/corpus/$t" "$WORK/seeds/$t" > "$WORK/$t.log" 2>&1 || true
  grep -E "^#[0-9]+: cov|INFO: fuzzed for|crashes|DONE" "$WORK/$t.log" | tail -3
  echo "inputs in the corpus: $(ls "$WORK/corpus/$t" | wc -l)"
  echo "inputs that broke a promise: $(ls "$WORK/artifacts/$t" | wc -l)"
done
