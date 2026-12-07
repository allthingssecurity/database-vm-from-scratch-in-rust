# Chapter 13 in PowerShell: a table made with CREATE TABLE, rows and
# queries in SQL, the programs they compile to (EXPLAIN), errors with
# the caret under the place, the users app on the library API, and the
# conformance suite. With wasmtime on the PATH, the wasm32-wasip2 build
# runs the suite too, and its transcript must equal the native one byte
# for byte. If SQLITE3 names a sqlite3 shell, the same 1,000 users in
# SQLite.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example users
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
$App = Join-Path $T 'examples\users.exe'
Set-Location $Work

Write-Output '-- a table, made with CREATE TABLE'
& $P init social.db; Check
& $P sql social.db ("CREATE TABLE users (id int PRIMARY KEY, name text, " +
  "city text, joined timestamp)"); Check
& $P catalog social.db

Write-Output '-- rows and queries'
Get-Content (Join-Path $Here 'social.sql') | & $P sql social.db; Check

Write-Output '-- the programs they compile to'
& $P sql social.db "EXPLAIN SELECT name FROM users WHERE city = 'Pune'"
& $P sql social.db "EXPLAIN SELECT name FROM users WHERE id = 3" |
  Select-Object -Last 10

Write-Output '-- errors'
& $P sql social.db "SELECT name FORM users"
& $P sql social.db "SELECT nmae FROM users"
& $P sql social.db "SELECT name FROM users WHERE city = 1"
& $P sql social.db "INSERT INTO users VALUES (3, 'Kay', 'Pune', 'soon')"
& $P sql social.db ("INSERT INTO users VALUES (6, 'Kay', 'Pune', NULL), " +
  "(3, 'Twice', 'Pune', NULL); SELECT name FROM users WHERE id = 6")
& $P check social.db | Select-Object -Last 1

Write-Output '-- the users app'
& $App app.db users.sql; Check
& $P sql app.db "SELECT name FROM users WHERE city = 'Pune'" |
  Select-Object -Last 1
& $P check app.db | Select-Object -Last 1

Write-Output '== the conformance suite'
Set-Location $C
& $Conf conformance --transcript (Join-Path $Work 'suite-native.txt') |
  Select-Object -Last 7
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
  Write-Output '== the same 1,000 users in SQLite'
  $Db = Join-Path $Work 'users.sqlite'
  Get-Content (Join-Path $Work 'users.sql') | & $env:SQLITE3 $Db
  ".stats vmstep`nSELECT name FROM users WHERE city = 'Pune';" |
    & $env:SQLITE3 $Db | Select-Object -Last 1
  Get-Content (Join-Path $Here 'sqlite.sql') | & $env:SQLITE3 $Db
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
