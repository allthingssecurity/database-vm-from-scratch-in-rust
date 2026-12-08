#!/bin/sh
# Node.js and Playwright's headless Chromium, Firefox and WebKit, for
# chapter 20; once per machine. On Linux without `node`, Node.js (the
# current LTS) comes from nodejs.org into ~/node and is linked into
# /usr/local/bin; elsewhere install Node.js 22 or later first.
# `playwright install --with-deps` also installs the libraries the
# browsers need (with sudo, on Linux).
set -e
cd "$(dirname "$0")"
if ! command -v node >/dev/null 2>&1 && [ "$(uname)" = Linux ]; then
  V=$(curl -fsSL https://nodejs.org/dist/index.json |
    python3 -c 'import json,sys; print(next(r["version"] for r in json.load(sys.stdin) if r["lts"]))')
  curl -fsSL "https://nodejs.org/dist/$V/node-$V-linux-x64.tar.xz" | tar -xJ -C ~
  rm -rf ~/node && mv ~/node-"$V"-linux-x64 ~/node
  sudo ln -sf ~/node/bin/node ~/node/bin/npm ~/node/bin/npx /usr/local/bin/
fi
node --version
npm ci --no-audit --no-fund
npx playwright install --with-deps chromium firefox webkit
npx playwright --version
