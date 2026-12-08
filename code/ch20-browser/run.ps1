# Chapter 20 in PowerShell: platodb in Chromium, Firefox and WebKit,
# headless, driven by Playwright (install it once: install.ps1).
#
# Natively: the social example writes social.db (10,000 users); the
# command line asks queries.sql and a key-value scan, then, in two more
# runs, writes writes.sql and chapter 18's sign-up (signup.txt) as one
# transaction, and checks the file. The conformance suite runs natively.
# Then in each browser: the suite; social.db imported, the same
# questions and writes, the file exported and given back to the command
# line; two tabs on one file; the browser killed while it commits, on
# OPFS and on the IndexedDB fallback; the app offline; a Firefox private
# window. Every answer is compared with the native one. BROWSERS picks
# browsers (default: all three); WORK the folder for the files.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example social
Check
$Pkg = Join-Path $Here 'web\pkg'
New-Item -ItemType Directory -Force $Pkg | Out-Null
foreach ($f in @('', 'suite')) {
  if ($f) {
    cargo build -q --locked --target wasm32-unknown-unknown --profile web `
      -p platodb-web --features $f
  } else {
    cargo build -q --locked --target wasm32-unknown-unknown --profile web `
      -p platodb-web
  }
  Check
  $Name = if ($f) { "platodb-$f.wasm" } else { 'platodb.wasm' }
  Copy-Item 'target\wasm32-unknown-unknown\web\platodb_web.wasm' `
    (Join-Path $Pkg $Name)
}
$T = Join-Path $C 'target\release'
$P = Join-Path $T 'platodb.exe'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
$env:WORK = $Work
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
$Native = Join-Path $Work 'native'
New-Item -ItemType Directory $Native | Out-Null
Set-Location $Here
if (-not (Test-Path 'node_modules')) { npm ci --no-audit --no-fund; Check }

# Writes a command's output to a file, as `> file 2>&1` does in sh,
# without PowerShell's own line endings.
function Save {
  param([string]$File, [scriptblock]$Run)
  $out = (& $Run 2>&1 | ForEach-Object { "$_" }) -join "`n"
  [IO.File]::WriteAllText($File, $out + "`n")
}
function Same {
  param([string]$A, [string]$B)
  $x = [IO.File]::ReadAllBytes($A); $y = [IO.File]::ReadAllBytes($B)
  return ($x.Length -eq $y.Length) -and
    (-not (Compare-Object $x $y -SyncWindow 0))
}

'== the modules'
Get-ChildItem $Pkg -Filter *.wasm | ForEach-Object { "{0,9} {1}" -f $_.Length, $_.Name }

'== native: social.db, the questions, the writes'
Set-Location $Native
& (Join-Path $T 'examples\social.exe') social.db 10000 2>&1 | Select-Object -Last 1
Copy-Item social.db written.db
$Q = Get-Content -Raw (Join-Path $Here 'queries.sql')
Save 'queries.txt' { $Q | & $P sql written.db }
Save 'scan.txt' { & $P kv scan written.db sessions limit 3 }
Save 'writes.txt' { Get-Content -Raw (Join-Path $Here 'writes.sql') | & $P sql written.db }
$B = Get-Content (Join-Path $Here 'signup.txt') | Where-Object { -not $_.StartsWith('--') }
[IO.File]::WriteAllText((Join-Path $Native 'builder.txt'), ($B -join "`n") + "`n")
Save 'txn.txt' { Get-Content -Raw builder.txt | & $P txn written.db }
Save 'check.txt' { & $P check written.db }
Get-Content queries.txt, scan.txt, writes.txt, txn.txt
Get-Content check.txt | Select-Object -Last 1
Set-Location $C
& (Join-Path $T 'platodb-conformance.exe') conformance --transcript (Join-Path $Work 'suite-native.txt') |
  Select-Object -Last 2
Set-Location $Here

'== the suite in the browsers'
node test/suite.mjs
Check
Get-ChildItem $Work -Filter 'suite-*.txt' | Where-Object { $_.Name -ne 'suite-native.txt' } |
  ForEach-Object {
    if (Same (Join-Path $Work 'suite-native.txt') $_.FullName) {
      "$($_.BaseName): the native build's transcript, byte for byte"
    } else { "$($_.BaseName): differs from the native transcript"; exit 1 }
  }

'== one file, both ways'
node test/roundtrip.mjs
Check
Set-Location $Work
foreach ($d in @('chromium', 'firefox', 'webkit')) {
  if (-not (Test-Path $d)) { continue }
  foreach ($f in @('queries', 'scan', 'writes', 'txn', 'builder')) {
    if (-not (Same "native\$f.txt" "$d\$f.txt")) {
      "${d}: $f.txt differs from the native one"; exit 1
    }
  }
  "${d}: queries, scan, writes, transaction and builder lines as native"
  Get-Content "$d\check.txt" | Select-Object -Last 1
  & $P check "$d\social.db" | Select-Object -Last 1
  Save "$d\native-queries.txt" { $Q | & $P sql "$d\social.db" }
  Copy-Item native\written.db again.db -Force
  Save 'again.txt' { $Q | & $P sql again.db }
  if (Same 'again.txt' "$d\native-queries.txt") {
    "${d}: its export asked natively gives the native answers"
  }
}
Get-ChildItem native\written.db, */social.db | Where-Object { $_.FullName -notlike '*native\social.db' } |
  ForEach-Object { "{0}  {1}" -f (Get-FileHash -Algorithm SHA256 $_.FullName).Hash.ToLower(), (Resolve-Path -Relative $_.FullName) }
Set-Location $Here

'== two tabs'
node test/tabs.mjs; Check
'== the browser killed while it commits'
if (-not $env:KILLS) { $env:KILLS = '20' }
node test/crash.mjs; Check
'== the same on the IndexedDB fallback'
$env:STORE = 'idb'
$env:KILLS = if ($env:IDB_KILLS) { $env:IDB_KILLS } else { '5' }
node test/crash.mjs; Check
Remove-Item env:STORE
'== offline'
node test/offline.mjs; Check
'== a private window'
node test/private.mjs; Check
