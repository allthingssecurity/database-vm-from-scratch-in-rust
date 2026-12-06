#!/bin/sh
# c = a + b on a stack machine (WebAssembly, add.wat) and on platodb's
# register machine (add.pasm). Needs wabt's wat2wasm and wasm-objdump.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli
P="$PWD/target/release/platodb"
WORK=${WORK:-$HERE/work}
mkdir -p "$WORK"
cd "$WORK"
wat2wasm --version
wat2wasm "$HERE/add.wat" -o add.wasm
wasm-objdump -d add.wasm | sed -n '/func\[0\]/,$p'
"$P" asm "$HERE/add.pasm" add.pbc
"$P" disasm add.pbc
rm -f stack.db stack.db-wal
"$P" init stack.db >/dev/null
"$P" run stack.db add.pbc 40 2
