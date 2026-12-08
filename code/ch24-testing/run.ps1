# Chapter 24 in PowerShell: platodb tested as serious databases are, in
# counts (run.sh says what each step shows). PG names a PostgreSQL
# connection for the comparison (psql's conninfo); WORK the folder for
# the files (work\ here). The fuzzing (fuzz.sh) needs Linux.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
$Run = Join-Path $Work 'run'
Remove-Item -Recurse -Force $Run -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Run | Out-Null
cargo build -q --locked --release -p platodb-cli -p platodb-conformance --features jit
Check
cargo build -q --locked --release -p platodb-conformance --example versus --example seeds
Check
$Suite = Join-Path $T 'platodb-conformance.exe'
$Ex = Join-Path $T 'examples'
Set-Location $Run

'== 20,000 random queries, seed 1, three oracles'
$env:PLATODB_JIT = 'off'
& $Suite --random-sql 20000 1 random.txt
'== the same queries with every program compiled by the JIT'
$env:PLATODB_JIT = 'always'
& $Suite --random-sql 20000 1 random-jit.txt | Select-Object -Last 1
Remove-Item env:PLATODB_JIT
if ((Get-FileHash random.txt).Hash -eq (Get-FileHash random-jit.txt).Hash) {
  "interpreted and compiled: the same $((Get-Content random.txt).Count) lines"
}
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
  '== the same queries, wasm32-wasip2 build'
  Push-Location $C
  cargo build -q --locked --release --target wasm32-wasip2 -p platodb-conformance
  Pop-Location
  wasmtime run --dir . (Join-Path $C 'target\wasm32-wasip2\release\platodb-conformance.wasm') `
    --random-sql 20000 1 random-wasm.txt | Select-Object -Last 1
  if ((Get-FileHash random.txt).Hash -eq (Get-FileHash random-wasm.txt).Hash) {
    'native and wasm32-wasip2: the same lines'
  }
}

if ($env:PG) {
  '== 2,000 random databases against SQLite and PostgreSQL, seed 24'
  & (Join-Path $Ex 'versus.exe') 2000 24 "pg=$($env:PG)"
} else {
  '== 2,000 random databases against SQLite, seed 24'
  & (Join-Path $Ex 'versus.exe') 2000 24
}

'== property tests (proptest)'
Push-Location $C
cargo test -q --locked --release -p platodb-conformance --test props 2>&1 |
  Select-String -Pattern '^test |test result'
Pop-Location

'== the deterministic simulation: 200 rounds, seed 1'
& $Suite --sim 200 1

'== three connections against a model of isolation: 100 rounds, seed 24'
& $Suite --txn-model 100 24 .

'== the fuzz targets'' seed inputs and the inputs kept in fuzz\regress'
& (Join-Path $Ex 'seeds.exe') seeds
Push-Location $C
$env:FUZZ_INPUTS = Join-Path $Run 'seeds'
cargo test -q --locked --release -p platodb-conformance --test fuzzed -- --nocapture 2>&1 |
  Select-String -Pattern 'replayed|more from|test result'
Remove-Item env:FUZZ_INPUTS
Pop-Location

'== the conformance suite, with sql/found.sql'
& $Suite (Join-Path $C 'conformance') --transcript suite.txt | Select-Object -Last 3
