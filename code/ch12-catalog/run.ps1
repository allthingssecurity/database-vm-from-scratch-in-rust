# Chapter 12 in PowerShell: keyspaces with a schema in the catalog,
# requests of the key-value front end, the programs they compile to, a
# program that tries to write the catalog, a keyspace dropped, the
# sessions app on the library API, and the conformance suite. With
# wasmtime on the PATH, the wasm32-wasip2 build runs the suite too, and
# its transcript must equal the native one byte for byte. If SQLITE3
# names a sqlite3 shell, the same keyspaces as SQLite tables.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example sessions
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
$App = Join-Path $T 'examples\sessions.exe'
Copy-Item (Join-Path $Here 'catalog.pasm') $Work
Set-Location $Work
$Token = "'QaZ_4Y7kvR2OljSc6BiXEs'"

Write-Output '-- keyspaces in the catalog'
& $P init social.db; Check
& $P keyspace create social.db sessions key=text value=int,timestamp; Check
& $P keyspace create social.db user_sessions key=int,text; Check
& $P keyspaces social.db
& $P catalog social.db

Write-Output '-- requests of the key-value front end'
& $P kv batch social.db put sessions $Token 42 ts:1796515200000000 ';' `
  put user_sessions 42 $Token; Check
& $P kv put social.db sessions "'Qb'" 7 ts:1796169600000001; Check
& $P kv get social.db sessions $Token; Check
& $P kv scan social.db user_sessions prefix 42; Check
& $P kv del social.db sessions "'Qb'"; Check
& $P kv put social.db sessions 1 2 3
& $P explain social.db get orders

Write-Output '-- the programs they compile to'
& $P explain social.db get sessions; Check
& $P explain social.db put sessions | Select-Object -Last 7
& $P explain social.db scan user_sessions prefix 42 limit 10 |
  Select-Object -Last 17

Write-Output '-- the catalog is read-only to programs'
& $P verify catalog.pasm

Write-Output '-- a keyspace dropped'
& $P keyspace drop social.db user_sessions; Check
& $P keyspaces social.db
& $P check social.db | Select-Object -Last 1

Write-Output '-- the sessions app'
& $App app.db; Check
& $P keyspaces app.db
& $P check app.db | Select-Object -Last 1

Write-Output '== the conformance suite'
Set-Location $C
& $Conf conformance --transcript (Join-Path $Work 'suite-native.txt') |
  Select-Object -Last 5
Check
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
  Write-Output '== the same, wasm32-wasip2 build'
  cargo build -q --locked --release --target wasm32-wasip2 `
    -p platodb-conformance
  Check
  $W = Join-Path $C 'target\wasm32-wasip2\release\platodb-conformance.wasm'
  wasmtime run --dir "conformance::conformance" --dir "${Work}::work" `
    $W conformance --transcript work/suite-wasm.txt | Select-Object -Last 2
  $a = Get-FileHash (Join-Path $Work 'suite-native.txt')
  $b = Get-FileHash (Join-Path $Work 'suite-wasm.txt')
  if ($a.Hash -eq $b.Hash) {
    Write-Output 'suite: native and wasm identical'
  } else {
    Write-Output 'suite: native and wasm DIFFER'
    exit 1
  }
}

if ($env:SQLITE3) {
  Write-Output '== the same keyspaces as SQLite tables'
  Get-Content (Join-Path $Here 'sqlite.sql') | & $env:SQLITE3 ':memory:'
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
