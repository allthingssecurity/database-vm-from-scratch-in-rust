#!/bin/sh
# Node.js (current LTS from nodejs.org), Playwright with headless Chromium,
# Firefox and WebKit, and SQLite's official WASM build from npm.
set -e
if [ ! -x ~/node/bin/node ]; then
  V=$(curl -fsSL https://nodejs.org/dist/index.json | python3 -c 'import json,sys; print(next(r["version"] for r in json.load(sys.stdin) if r["lts"]))')
  curl -fsSL https://nodejs.org/dist/$V/node-$V-linux-x64.tar.xz | tar -xJ -C ~
  mv ~/node-$V-linux-x64 ~/node
fi
export PATH=$HOME/node/bin:$PATH
node --version
cd ~/web
[ -f package.json ] || npm init -y >/dev/null
npm i -s playwright @sqlite.org/sqlite-wasm
/usr/bin/time -f "playwright install --with-deps: %e s" \
  npx playwright install --with-deps chromium firefox webkit > pw-install.log 2>&1
npx playwright --version
npm ls --depth=0
