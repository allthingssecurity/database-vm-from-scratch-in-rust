#!/bin/sh
# Install swap, Rust (rustup) and wasmtime, PostgreSQL 19, SQLite 3.54.1
# and the storage lab tools (fio, nvme-cli, perf) on a lab VM.
# Usage: ./setup-vm.sh NAME
cd "$(dirname "$0")"
NAME=${1:?usage: setup-vm.sh NAME}
# A VM that free-vm.sh has just created needs half a minute before SSH works.
./wait.sh "$NAME" && ./copy-to.sh "$NAME" inside-vm-setup.sh &&
  ./on.sh "$NAME" 'sh inside-vm-setup.sh'
