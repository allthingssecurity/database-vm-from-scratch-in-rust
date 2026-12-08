# Chapter 18 in PowerShell: the social example writes every model of the
# app into one file (users and posts, a follows graph, profile
# documents, two session keyspaces). Then the signature query, a join
# feeding a graph walk feeding document fields, as one statement: its
# plan, its run, its program saved as assembly and verified, its
# reference-program run, and the same rows from plain joins. One sign-up
# as one transaction over four models (platodb txn), and one that fails
# at its third request and leaves nothing. Then the kill loop of
# four-model transactions, one snapshot against two round trips, and
# the conformance suite. With wasmtime on the PATH, the wasm32-wasip2
# build runs the suite too, and its transcript must equal the native
# one. If SQLITE3 names a sqlite3 shell, the same query and sign-up in
# SQLite (sqlite.sql's last part uses .shell with sh syntax and is
# skipped here).
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example social `
  --example snapshot
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
$Kills = if ($env:KILLS) { $env:KILLS } else { '100' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Copy-Item (Join-Path $Here 'signup.txt') $Work
Copy-Item (Join-Path $Here 'signup-again.txt') $Work
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
$App = Join-Path $T 'examples\social.exe'
Set-Location $Work

function Sql {
  param([hashtable]$EnvVars, [string[]]$Rest)
  foreach ($k in $EnvVars.Keys) { Set-Item "env:$k" $EnvVars[$k] }
  & $P sql social.db @Rest 2>&1
  foreach ($k in $EnvVars.Keys) { Remove-Item "env:$k" }
}
$Pages = @{PLATODB_PAGES = '1'}
$Ref = @{PLATODB_PAGES = '1'; PLATODB_REFERENCE = '1'}
$Sig = (Get-Content -Raw (Join-Path $Here 'signature.sql')).Trim()
$Joins = (Get-Content -Raw (Join-Path $Here 'joins.sql')).Trim()
$Counts = 'SELECT count(*) FROM users; SELECT count(*) FROM follows; ' +
  'SELECT count(*) FROM profiles'
$Nova = 'SELECT * FROM GRAPH_TABLE (social ' +
  'MATCH (n WHERE n.id = 100001)-[e]->(m) ' +
  'COLUMNS (n.name, e.since, m.name AS follows))'

Write-Output '-- the social app: five tables and keyspaces, four models'
& $App social.db 100000 . 2>&1
Check
& $P check social.db | Select-Object -Last 1
& $P keyspaces social.db
Write-Output '-- the signature query'
Sql @{} "EXPLAIN QUERY PLAN $Sig"
Sql $Pages $Sig
Sql @{} "EXPLAIN ANALYZE $Sig"
Write-Output '-- its program, as assembly, verified and run'
Sql @{} "EXPLAIN $Sig" | Set-Content signature.pasm
& $P verify signature.pasm 2>&1
& $P run social.db signature.pasm 2>&1
Write-Output '-- the same with expand''s reference program'
Sql $Ref $Sig
Write-Output '-- the same rows from joins of follows'
Sql @{} "EXPLAIN QUERY PLAN $Joins"
Sql $Pages $Joins
Write-Output '-- one sign-up, five requests, one transaction'
Get-Content signup.txt | & $P txn social.db explain 2>&1 |
  Set-Content signup.pasm
& $P verify signup.pasm 2>&1
Get-Content signup.txt | & $P txn social.db 2>&1
Sql @{} $Nova
Sql @{} 'SELECT doc FROM profiles WHERE id = 100001'
& $P kv scan social.db user_sessions prefix 100001 2>&1
Sql @{} $Counts
Write-Output '-- a sign-up that fails at its third request'
Get-Content signup-again.txt | & $P txn social.db 2>&1
Sql @{} $Counts
Sql @{} 'SELECT * FROM users WHERE id = 100002'
& $P kv scan social.db user_sessions prefix 100002 2>&1
& $P check social.db 2>&1

Write-Output "== kill -9 (Stop-Process), $Kills times, during four-model transactions"
& $P debug xcrash (Join-Path $Work 'xcrash.db') "kills=$Kills" seed=18 2>&1
& $P check (Join-Path $Work 'xcrash.db') 2>&1
Write-Output '== one snapshot against two round trips'
Copy-Item social.db snapshot.db
& (Join-Path $T 'examples\snapshot.exe') snapshot.db 2>&1
& $P check snapshot.db | Select-Object -Last 1

Write-Output '== the conformance suite'
Set-Location $C
& $Conf conformance --transcript (Join-Path $Work 'suite-native.txt') |
  Select-Object -Last 2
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
  Write-Output '== the same in SQLite: tables, JSON, a recursive walk'
  $Db = Join-Path $Work 'social.sqlite'
  Get-Content (Join-Path $Work 'social-sqlite.sql') | & $env:SQLITE3 $Db |
    Out-Null
  $Lines = Get-Content (Join-Path $Here 'sqlite.sql')
  $Cut = ($Lines | Select-String -Pattern 'one snapshot needs BEGIN' |
    Select-Object -First 1).LineNumber - 1
  $Lines[0..($Cut - 1)] | & $env:SQLITE3 $Db 2>&1
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
