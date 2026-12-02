#!/bin/sh
# Chapter 8 on your own machine: the sync tests with their counts, the
# first write after opening (a checkpoint and a new WAL header before any
# frame), and 300 commits in each sync mode. The timings are your
# machine's; the power-cut tests are Linux scripts (README.md). WORK names
# the folder for the files (default: work/ here).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
echo "== the sync tests"
cargo test -q --locked --release -p platodb-store --test sync -- --nocapture \
  2>&1 | grep -v -e '^$' -e '^running' -e '^test result'
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
rm -rf "$WORK"
mkdir -p "$WORK"
cd "$WORK"
echo "== the first write after opening"
"$P" init t.db
"$P" kv put t.db 1 "'one'"
PLATODB_TRACE=wal,txn "$P" kv put t.db 2 "'two'"
echo "== 300 commits in each sync mode"
for mode in full barrier fsync off; do
  rm -f c.db c.db-wal
  "$P" init c.db >/dev/null
  PLATODB_SYNC=$mode "$P" debug commits c.db 300
done
