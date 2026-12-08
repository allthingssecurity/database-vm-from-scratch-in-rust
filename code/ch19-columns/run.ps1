# Chapter 19 in PowerShell: the social example of chapter 18 (100,000
# users, 249,840 posts); one post inserted and the pages its commit
# wrote; four questions about many posts and one about one post
# (analytics.sql) on the rows; the posts given a column copy, what it
# holds, the same questions on it, one of them as a program (assembly,
# verified, run), and the same insert again; the layout policy on users
# (policy.sql); the lineitem example and Q1 and Q6 derived from TPC-H
# (tpch.sql), on the rows and on a copy. Then the kill loop on a table
# with a column copy, and the conformance suite. With wasmtime on the
# PATH, the wasm32-wasip2 build runs the suite too, and its transcript
# must equal the native one. If SQLITE3 or DUCKDB names a shell, the
# same questions there.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example social `
  --example lineitem
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
$Kills = if ($env:KILLS) { $env:KILLS } else { '100' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
Set-Location $Work

function Questions {
  param([string]$File, [string]$Db)
  foreach ($q in Get-Content (Join-Path $Here $File)) {
    if ($q.StartsWith('--')) { continue }
    & $P sql $Db "EXPLAIN QUERY PLAN $q" 2>&1
    $env:PLATODB_PAGES = '1'
    & $P sql $Db $q 2>&1
    Remove-Item env:PLATODB_PAGES
  }
}
function Commit-Frames {
  param([string]$Sql)
  $env:PLATODB_TRACE = 'txn'
  & $P sql social.db $Sql 2>&1 | Select-String -SimpleMatch 'commit,'
  Remove-Item env:PLATODB_TRACE
}
$Ins1 = "INSERT INTO posts VALUES (249841, 77, " +
  "TIMESTAMP '2026-12-06 09:00:00', 'new photo')"
$Ins2 = "INSERT INTO posts VALUES (249842, 77, " +
  "TIMESTAMP '2026-12-06 09:05:00', 'new photo')"

Write-Output '-- the social app'
& (Join-Path $T 'examples\social.exe') social.db 100000 . 2>&1
Check
Write-Output '-- one post inserted: the pages its commit wrote'
Commit-Frames $Ins1
Write-Output '-- the questions, on the rows'
Questions 'analytics.sql' 'social.db'
Write-Output '-- the posts get a column copy, in the same file'
& $P sql social.db 'ALTER TABLE posts SET (layout = columnar)' 2>&1
& $P keyspaces social.db 2>&1 | Select-String -SimpleMatch 'posts'
& $P columns social.db posts 2>&1
Write-Output '-- the same questions, on the column copy'
Questions 'analytics.sql' 'social.db'
Write-Output '-- one of them as a program: assembly, verified, run'
$Q2 = (Get-Content (Join-Path $Here 'analytics.sql') |
  Where-Object { -not $_.StartsWith('--') })[1]
& $P sql social.db "EXPLAIN $Q2" 2>&1 | Set-Content count.pasm
Get-Content count.pasm | Where-Object { -not $_.StartsWith('.reg') }
& $P verify count.pasm 2>&1
& $P run social.db count.pasm 2>&1
Write-Output '-- one post inserted, with the copy'
Commit-Frames $Ins2
& $P columns social.db posts 2>&1 | Select-Object -Skip 1 -First 1
Write-Output '-- the layout policy: users'
$env:PLATODB_PAGES = '1'
Get-Content (Join-Path $Here 'policy.sql') | & $P sql social.db 2>&1
Remove-Item env:PLATODB_PAGES
& $P check social.db 2>&1
Write-Output '-- lineitem: Q1 and Q6 derived from TPC-H, on the rows'
& (Join-Path $T 'examples\lineitem.exe') lineitem.db 150000 . 2>&1
Check
Questions 'tpch.sql' 'lineitem.db'
Write-Output '-- the same on a column copy'
& $P sql lineitem.db 'ALTER TABLE lineitem SET (layout = columnar)' 2>&1
& $P columns lineitem.db lineitem 2>&1
Questions 'tpch.sql' 'lineitem.db'
& $P check lineitem.db 2>&1

Write-Output "== kill -9 (Stop-Process), $Kills times, a table with a column copy"
& $P debug sqlcrash crash.db "kills=$Kills" seed=19 layout=columnar 2>&1
& $P check crash.db 2>&1
& $P columns crash.db t 2>&1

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

Set-Location $Work
if ($env:SQLITE3) {
  Write-Output '== the same questions in SQLite (rows only)'
  $Db = Join-Path $Work 'social.sqlite'
  Get-Content 'social-sqlite.sql' | & $env:SQLITE3 $Db | Out-Null
  Get-Content (Join-Path $Here 'sqlite-load.sql') | & $env:SQLITE3 $Db
  Get-Content (Join-Path $Here 'sqlite.sql') | & $env:SQLITE3 $Db 2>&1
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
if ($env:DUCKDB) {
  Write-Output '== the same questions in DuckDB (columns only)'
  Get-Content (Join-Path $Here 'duckdb.sql') |
    & $env:DUCKDB -no-agent posts.duckdb 2>&1
} else {
  Write-Output 'DUCKDB is not set: the DuckDB comparison is skipped (README.md)'
}
