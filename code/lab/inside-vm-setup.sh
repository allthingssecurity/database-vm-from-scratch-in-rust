#!/bin/sh
# Runs inside the lab VM (Ubuntu 24.04, x86-64): swap for the Rust compiler on
# a 1 GB machine, Ubuntu's own Rust toolchain, the reference databases
# (PostgreSQL 18 from the PGDG repository, SQLite 3) and the tools the book
# uses to measure storage: fio, nvme-cli, perf, strace, gdb.
set -e
RUST=${RUST:-1.97}     # rustc-1.97 and cargo-1.97 are in noble-updates
PG=${PG:-18}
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
  build-essential pkg-config git "rustc-$RUST" "cargo-$RUST" \
  "rustfmt-$RUST" "rust-$RUST-clippy" \
  "postgresql-$PG" sqlite3 libsqlite3-dev python3-psycopg \
  fio nvme-cli gdb strace jq python3 hyperfine time bc \
  linux-tools-common "linux-tools-$(uname -r)" >/dev/null
# Ubuntu installs the versioned toolchain under /usr/lib/rust-$RUST/bin;
# plain `cargo`, `rustc`, `rustfmt` and `cargo clippy` point there.
for b in /usr/lib/rust-"$RUST"/bin/*; do
  sudo ln -sf "$b" /usr/local/bin/"$(basename "$b")"
done
echo "kernel $(uname -r)"
rustc --version; cargo --version
psql --version; sqlite3 --version | cut -d' ' -f1-2
python3 -c 'import psycopg; print("psycopg", psycopg.__version__)'
fio --version; perf --version
