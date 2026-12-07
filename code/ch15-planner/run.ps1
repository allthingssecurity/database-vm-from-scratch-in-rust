# Chapter 15 in PowerShell: the users app's 1,000 users, chapter 14's
# 2,000 posts and follows.sql's 2,998 follows; then joins: the plan the
# planner picks, its estimates beside the real counts, the program of a
# hash join, every join method forced in turn, a plan before and after
# ANALYZE, the war story's mistake, a three-table join, a hash join that
# spills into batches, and a range seek. Then four sqllogictest files
# (downloaded once into slt\, checked by SHA-256) and the
# conformance suite. With wasmtime on the PATH, the wasm32-wasip2 build
# runs the suite too, and its transcript must equal the native one. If
# SQLITE3 names a sqlite3 shell, the same joins in SQLite.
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

# platodb sql with environment variables set for one command.
function Sql {
  param([hashtable]$EnvVars, [string[]]$Rest)
  foreach ($k in $EnvVars.Keys) { Set-Item "env:$k" $EnvVars[$k] }
  & $P sql app.db @Rest 2>&1
  foreach ($k in $EnvVars.Keys) { Remove-Item "env:$k" }
}
$TL = 'SELECT p.title FROM follows f JOIN posts p ON p.author = f.dst ' +
  'WHERE f.src = 42'
$Cel = 'SELECT f.src, p.title FROM follows f JOIN posts p ' +
  'ON p.author = f.dst WHERE f.dst = 1'
$War = 'SELECT u.name, p.title FROM users u, follows f, posts p ' +
  'WHERE u.id = 1 AND f.dst = u.id AND p.author = f.src'
$War1 = 'SELECT u.name, p.title FROM users u, follows f, posts p ' +
  'WHERE u.id = 1 AND f.dst = 1 AND p.author = f.src'
$Three = 'SELECT u.name, p.title FROM users u JOIN follows f ' +
  'ON f.src = u.id JOIN posts p ON p.author = u.id ' +
  "WHERE f.dst = 1 AND u.city = 'Pune'"
$All = 'SELECT count(*), sum(f.src), sum(p.id) FROM follows f ' +
  'JOIN posts p ON p.author = f.dst'
$Small = @{PLATODB_SORT_MEM = '16384'}
$Forced = @{PLATODB_SORT_MEM = '16384'; PLATODB_DISABLE = 'index,nested'}

Write-Output '-- 1,000 users, 2,000 posts, 2,998 follows'
& $App app.db users.sql | Select-Object -Last 1; Check
Get-Content (Join-Path $Here '..\ch14-indexes\posts.sql') | & $P sql app.db 2>&1
Get-Content (Join-Path $Here 'follows.sql') | & $P sql app.db 2>&1
Write-Output '-- the posts of the people user 42 follows, no index on posts.author'
Sql @{} "EXPLAIN QUERY PLAN $TL"
Sql @{PLATODB_PAGES = '1'} $TL | Select-Object -Last 1
Sql @{} "EXPLAIN ANALYZE $TL" | Select-Object -Last 1
Sql @{} "EXPLAIN $TL" | Where-Object { $_ -notmatch '^\.reg' }
Write-Output '-- the same, by nested loops only'
Sql @{PLATODB_DISABLE = 'hash'} "EXPLAIN ANALYZE $TL"
Write-Output '-- with an index on posts.author'
Sql @{} 'CREATE INDEX posts_author ON posts (author)'
Sql @{} "EXPLAIN ANALYZE $TL"
Sql @{PLATODB_DISABLE = 'index'} "EXPLAIN ANALYZE $TL"
Write-Output '-- the followers of user 1 and their posts, before ANALYZE'
Sql @{} "EXPLAIN ANALYZE $Cel"
Sql @{} 'ANALYZE'
Sql @{} ("SELECT * FROM platodb_stat WHERE tbl = 'follows' " +
  "AND col = 'dst'")
Write-Output '-- after ANALYZE'
Sql @{} "EXPLAIN ANALYZE $Cel"
Sql @{PLATODB_DISABLE = 'hash'} "EXPLAIN ANALYZE $Cel"
Write-Output '-- the same user 1, named through users'
Sql @{} "EXPLAIN ANALYZE $War"
Sql @{PLATODB_DISABLE = 'index'} "EXPLAIN ANALYZE $War"
Sql @{} "EXPLAIN ANALYZE $War1"
Write-Output '-- three tables'
Sql @{} "EXPLAIN ANALYZE $Three"
Write-Output '-- every follow with the posts of its user, in 4 MiB of query memory'
Sql @{} "EXPLAIN QUERY PLAN $All"
Sql @{PLATODB_PAGES = '1'} $All
Write-Output '-- in 16 KiB, then in 16 KiB with the hash join forced'
Sql $Small "EXPLAIN QUERY PLAN $All"
Sql ($Small + @{PLATODB_PAGES = '1'}) $All
Sql $Forced "EXPLAIN ANALYZE $All"
Sql ($Forced + @{PLATODB_PAGES = '1'}) $All
Write-Output '-- a range of keys'
Sql @{} 'EXPLAIN ANALYZE SELECT title FROM posts WHERE id > 1995'
Sql @{} ('EXPLAIN ANALYZE SELECT count(*) FROM follows ' +
  'WHERE src = 7 AND dst >= 2 AND dst < 500')

Write-Output "== sqllogictest: chapter 14's three files and select5 (joins)"
$Slt = Join-Path $Here 'slt'
New-Item -ItemType Directory -Force $Slt | Out-Null
$Base = 'https://raw.githubusercontent.com/gregrahn/sqllogictest/' +
  'c93ac416f05635ff5cc490009add936d9753d01d/test'
$Want = [ordered]@{
  'index/delete/1/slt_good_0'   = @('delete_1', 'd9589860a9111f5abca7027c1b41fdcbc268d129748e788cd612905f09bce008')
  'index/orderby/10/slt_good_0' = @('orderby_10', '803eaa3197d04e871be2b9be9763d3e1a64d2bfd4358852a5425b36dfe36165d')
  'index/between/1/slt_good_0'  = @('between_1', '1303814093ce3643286131731bb8d88877959ef5d61832bec329273476809256')
  'select5'                     = @('select5', '049a5d0bf90999c56db2d5880ef28febdc88906526f87069cc96af9f84c99869')
}
$Files = @()
foreach ($d in $Want.Keys) {
  $name = $Want[$d][0] + '.test'
  $f = Join-Path $Slt $name
  if (-not (Test-Path $f)) {
    try { Invoke-WebRequest "$Base/$d.test" -OutFile $f } catch {}
  }
  if ((Test-Path $f) -and
      (Get-FileHash -Algorithm SHA256 $f).Hash.ToLower() -eq $Want[$d][1]) {
    $Files += $name
  } else {
    Write-Output "${name}: not downloaded or not the expected file; skipped"
  }
}
if ($Files.Count -gt 0) {
  Push-Location $Slt
  & $Conf --slt @Files
  Pop-Location
}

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
  Write-Output '== the same joins in SQLite'
  $Db = Join-Path $Work 'social.sqlite'
  Get-Content (Join-Path $Work 'users.sql') | & $env:SQLITE3 $Db
  function Steps([string]$q) {
    ".stats vmstep`n$q;" | & $env:SQLITE3 $Db | Select-Object -Last 1
  }
  (Get-Content (Join-Path $Here '..\ch14-indexes\posts.sql')) -replace
    'int PRIMARY KEY', 'INTEGER PRIMARY KEY' | & $env:SQLITE3 $Db
  Get-Content (Join-Path $Here 'follows.sql') | & $env:SQLITE3 $Db
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $TL"
  Steps $TL
  & $env:SQLITE3 $Db 'CREATE INDEX posts_author ON posts (author)'
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $TL"
  Steps $TL
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $Cel"
  Steps $Cel
  & $env:SQLITE3 $Db 'ANALYZE'
  & $env:SQLITE3 $Db 'SELECT * FROM sqlite_stat1'
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $Cel"
  Steps $Cel
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $War"
  Steps $War
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $Three"
  Steps $Three
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $All"
  & $env:SQLITE3 $Db $All
  Steps $All
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
