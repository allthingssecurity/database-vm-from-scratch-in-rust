# Node.js packages and Playwright's headless Chromium, Firefox and WebKit,
# for chapter 20, once per machine, in PowerShell. Install Node.js 22 or
# later first (https://nodejs.org).
Set-Location $PSScriptRoot
node --version
npm ci --no-audit --no-fund
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
npx playwright install chromium firefox webkit
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
npx playwright --version
