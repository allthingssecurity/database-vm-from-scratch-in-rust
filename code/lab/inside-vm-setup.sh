#!/bin/sh
# Runs inside the lab VM (Ubuntu 24.04, x86-64): the Rust toolchain through
# rustup, with the two wasm targets and the wasmtime CLI; the reference
# databases (PostgreSQL 19 from the PGDG repository, the official SQLite
# 3.54.1 command line tools); and the tools the book uses to measure
# storage: fio, nvme-cli, perf, strace, gdb.
set -e
RUST=${RUST:-1.100.1}
WASMTIME=${WASMTIME:-v51.0.0}
PG=${PG:-19}
# sqlite.org names its files by version (3.54.1 = 3540100) under the year
# of the release, and lists a SHA3-256 hash for each on its download page.
SQLITE=${SQLITE:-3540100}
SQLITE_YEAR=${SQLITE_YEAR:-2026}
SHA3=555635de98534d87a67ee2e6e1b0d79f494b1b33b223477d3e7a8ea0c66e416f
SQLITE_SHA3=${SQLITE_SHA3:-$SHA3}
if ! swapon --show | grep -q /swapfile; then
  sudo fallocate -l 2G /swapfile && sudo chmod 600 /swapfile
  sudo mkswap /swapfile >/dev/null && sudo swapon /swapfile
  echo '/swapfile none swap sw 0 0' | sudo tee -a /etc/fstab >/dev/null
fi
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
sudo apt-get update -qq
sudo -E apt-get install -y -qq postgresql-common >/dev/null
# The PGDG repository has every PostgreSQL major version for Ubuntu 24.04.
[ -f /etc/apt/sources.list.d/pgdg.sources ] ||
  sudo /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y >/dev/null 2>&1
sudo -E apt-get install -y -qq \
  build-essential pkg-config git curl unzip \
  "postgresql-$PG" python3-psycopg \
  fio nvme-cli gdb strace jq python3 hyperfine time bc \
  linux-tools-common "linux-tools-$(uname -r)" >/dev/null
# Rust from rustup, as on the reader's own machine (chapter 2).
[ -x "$HOME/.cargo/bin/rustup" ] ||
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y \
    --profile minimal --default-toolchain "$RUST" -c rustfmt,clippy \
    -t wasm32-unknown-unknown,wasm32-wasip2 >/dev/null 2>&1
curl -sSf https://wasmtime.dev/install.sh |
  bash -s -- --version "$WASMTIME" >/dev/null 2>&1
# A one-shot ssh command (on.sh, locked.sh) reads no profile, so the PATH
# lines rustup and wasmtime add do not apply there: link the binaries.
for b in "$HOME"/.cargo/bin/* "$HOME"/.wasmtime/bin/wasmtime; do
  sudo ln -sf "$b" /usr/local/bin/
done
# SQLite: the official build of the command line tools (sqlite3,
# sqlite3_analyzer, sqldiff, sqlite3_rsync). Ubuntu 24.04 has only 3.45.1.
Z=sqlite-tools-linux-x64-$SQLITE.zip
D=$(mktemp -d)
# sqlite.org does not answer every cloud address (it timed out from one of
# our VMs): then download the zip yourself and copy it to the VM first,
# ./copy-to.sh NAME sqlite-tools-linux-x64-3540100.zip; the hash still counts.
[ -f "$HOME/$Z" ] && cp "$HOME/$Z" "$D/$Z" ||
  curl -fsS -o "$D/$Z" "https://www.sqlite.org/$SQLITE_YEAR/$Z"
python3 - "$D/$Z" "$SQLITE_SHA3" <<'EOF'
import hashlib, sys
h = hashlib.sha3_256(open(sys.argv[1], "rb").read()).hexdigest()
sys.exit(f"SHA3-256 mismatch: {h}" if h != sys.argv[2] else 0)
EOF
unzip -q -o "$D/$Z" -d "$D/x"
for t in sqlite3 sqlite3_analyzer sqldiff sqlite3_rsync; do
  sudo install -m 755 "$(find "$D/x" -name "$t" -type f)" /usr/local/bin/
done
rm -rf "$D"
echo "kernel $(uname -r)"
rustc --version; cargo --version
rustup target list --installed | tr '\n' ' '; echo
wasmtime --version
psql --version; sqlite3 --version | cut -d' ' -f1-2
python3 -c 'import psycopg; print("psycopg", psycopg.__version__)'
fio --version; perf --version
