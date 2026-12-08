# Chapter 17 in PowerShell: the follows example's 100,000 users and
# 550,068 follows in two ordinary tables; one hop as a join; CREATE GRAPH
# over the two tables, and its index for walking backwards; one hop as a
# GRAPH_TABLE pattern, its plan and its program, with the intrinsic
# expand and with its reference program; a celebrity's followers;
# friends of friends; walks of one to three hops and of one to six, and
# what fuel does to a long one; a pattern with no bound, refused by the
# parser, and a walk with no bound in assembly, refused by the verifier.
# Then the conformance suite. With wasmtime on the PATH, the
# wasm32-wasip2 build runs the suite too, and its transcript must equal
# the native one. If SQLITE3 names a sqlite3 shell, the same walks in
# SQLite, as recursive CTEs.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example follows
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Copy-Item (Join-Path $Here 'chase.pasm') $Work
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
$App = Join-Path $T 'examples\follows.exe'
Set-Location $Work

# platodb sql with environment variables set for one command.
function Sql {
  param([hashtable]$EnvVars, [string[]]$Rest)
  foreach ($k in $EnvVars.Keys) { Set-Item "env:$k" $EnvVars[$k] }
  & $P sql follows.db @Rest 2>&1
  foreach ($k in $EnvVars.Keys) { Remove-Item "env:$k" }
}
$Pages = @{PLATODB_PAGES = '1'}
$Ref = @{PLATODB_PAGES = '1'; PLATODB_REFERENCE = '1'}
$Join1 = 'SELECT u.id, u.name, u.city, f.since FROM follows f ' +
  'JOIN users u ON u.id = f.dst WHERE f.src = 4242'
$Hop1 = 'SELECT * FROM GRAPH_TABLE (social ' +
  'MATCH (a IS users WHERE a.id = 4242)-[e IS follows]->(b IS users) ' +
  'COLUMNS (b.id, b.name, b.city, e.since))'
$Fans = 'SELECT count(*) FROM GRAPH_TABLE (social ' +
  'MATCH (c WHERE c.id = 7)<-[IS follows]-(f) COLUMNS (f.id))'
$Fof = 'SELECT count(*) FROM GRAPH_TABLE (social ' +
  'MATCH (a WHERE a.id = 4242)->(b)->(c) COLUMNS (c.id))'
$FofJoin = 'SELECT count(*) FROM follows f1, follows f2 ' +
  'WHERE f1.src = 4242 AND f2.src = f1.dst'
$FofDistinct = 'SELECT c FROM GRAPH_TABLE (social ' +
  'MATCH (a WHERE a.id = 4242)->(b)->(c) COLUMNS (c.id AS c)) GROUP BY c'
$Walk3 = 'SELECT count(*) FROM GRAPH_TABLE (social ' +
  'MATCH (a WHERE a.id = 4242)-[IS follows]->{1,3}(b) COLUMNS (b.id))'
$Walk3Distinct = 'SELECT b FROM GRAPH_TABLE (social ' +
  'MATCH (a WHERE a.id = 4242)-[IS follows]->{1,3}(b) ' +
  'COLUMNS (b.id AS b)) GROUP BY b'
$Walk6 = 'SELECT count(*) FROM GRAPH_TABLE (social ' +
  'MATCH (a WHERE a.id = 4242)-[IS follows]->{1,6}(b) COLUMNS (b.id))'
$NoBound = 'SELECT count(*) FROM GRAPH_TABLE (social ' +
  'MATCH (a WHERE a.id = 4242)-[IS follows]->{1,}(b) COLUMNS (b.id))'

Write-Output '-- 100,000 users and who follows whom'
& $App follows.db 100000 follows-sqlite.sql users-pg.tsv follows-pg.tsv
Check
& $P check follows.db | Select-Object -Last 1
Write-Output '-- one hop, as chapter 15 wrote it: a join'
Sql $Pages $Join1
Write-Output '-- the graph: a definition over the two tables'
Sql @{} 'EXPLAIN CREATE GRAPH social EDGE follows FROM users TO users'
Sql @{} 'CREATE GRAPH social EDGE follows FROM users TO users'
Sql @{} 'SELECT definition FROM platodb_graph'
& $P check follows.db | Select-String 'index'
Write-Output '-- one hop, as a pattern'
Sql @{} "EXPLAIN QUERY PLAN $Hop1"
Sql $Pages $Hop1
Sql @{} "EXPLAIN $Hop1" | Where-Object { $_ -notmatch '^\.reg' }
Write-Output '-- expand and its reference program'
Sql $Ref $Hop1
Sql @{PLATODB_REFERENCE = '1'} "EXPLAIN $Hop1" |
  Where-Object { $_ -notmatch '^\.reg' }
Write-Output '-- backwards: a celebrity''s followers'
Sql @{} "EXPLAIN ANALYZE $Fans"
Sql $Pages $Fans
Write-Output '-- two hops: friends of friends'
Sql $Pages $Fof
Sql $Pages $FofJoin
Sql @{} "EXPLAIN ANALYZE $FofDistinct"
Write-Output '-- walks of one to three hops'
Sql @{} "EXPLAIN QUERY PLAN $Walk3"
Sql $Pages $Walk3
Sql @{} "EXPLAIN $Walk3" | Where-Object { $_ -notmatch '^\.reg' }
Sql @{} "EXPLAIN ANALYZE $Walk3Distinct"
Sql $Ref $Walk3
Write-Output '-- six hops, and fuel'
Sql $Pages $Walk6
Sql @{PLATODB_FUEL = '100000'} $Walk6
Write-Output '-- no bound'
Sql @{} $NoBound
& $P verify chase.pasm 2>&1
$env:PLATODB_VERIFY = 'off'; $env:PLATODB_FUEL = '2000'
& $P run follows.db chase.pasm 7 2>&1 | Select-Object -Last 4
Remove-Item env:PLATODB_VERIFY; Remove-Item env:PLATODB_FUEL
& $P check follows.db | Select-Object -Last 1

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
  Write-Output '== the same walks in SQLite, as recursive CTEs'
  $Db = Join-Path $Work 'follows.sqlite'
  Get-Content (Join-Path $Work 'follows-sqlite.sql') | & $env:SQLITE3 $Db
  function Sq([string]$q) { & $env:SQLITE3 $Db $q 2>&1 }
  function Steps([string]$q) {
    ".stats vmstep`n$q;" | & $env:SQLITE3 $Db | Select-Object -Last 1
  }
  Sq 'SELECT count(*) FROM users'
  Sq 'SELECT count(*) FROM follows'
  Sq 'PRAGMA page_count'
  Sq 'CREATE INDEX follows_dst ON follows (dst)'
  Sq 'PRAGMA page_count'
  $W3 = 'WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL ' +
    'SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v ' +
    'WHERE w.d < 3)'
  $W6 = 'WITH RECURSIVE w(v, d) AS (SELECT 4242, 0 UNION ALL ' +
    'SELECT f.dst, w.d + 1 FROM w JOIN follows f ON f.src = w.v ' +
    'WHERE w.d < 6)'
  foreach ($q in @(
      ('SELECT u.id, u.name FROM follows f JOIN users u ' +
        'ON u.id = f.dst WHERE f.src = 4242'),
      'SELECT count(*) FROM follows WHERE dst = 7',
      $FofJoin,
      "$W3 SELECT count(*) FROM w WHERE d >= 1",
      "$W3 SELECT count(DISTINCT v) FROM w WHERE d >= 1",
      "$W6 SELECT count(*) FROM w WHERE d >= 1")) {
    Sq "EXPLAIN QUERY PLAN $q"
    Sq $q
    Steps $q
  }
  Write-Output '-- UNION keeps each user once, so it ends: everyone reachable'
  $q = 'WITH RECURSIVE r(v) AS (SELECT 4242 UNION ' +
    'SELECT f.dst FROM r JOIN follows f ON f.src = r.v) ' +
    'SELECT count(*) FROM r'
  Sq $q
  Steps $q
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
