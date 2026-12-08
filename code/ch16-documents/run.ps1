# Chapter 16 in PowerShell: the profiles example's 100,000 profiles as
# JSON documents in a collection; then queries by path, a lookup by
# handle and a count by city, with no index and with a path index on
# each path; ANALYZE and the statistics of an indexed path; the links as
# rows with JSON_TABLE, and JSON_EXISTS with a filter; a write that keeps
# the path indexes in step; a document joined to a SQL table; and the
# profiles shredded into two tables. Then the conformance suite. With
# wasmtime on the PATH, the wasm32-wasip2 build runs the suite too, and
# its transcript must equal the native one. If SQLITE3 names a sqlite3
# shell, the same documents in SQLite, as its JSONB.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
cargo build -q --locked --release -p platodb --example profiles
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
$App = Join-Path $T 'examples\profiles.exe'
Set-Location $Work

# platodb sql with environment variables set for one command.
function Sql {
  param([hashtable]$EnvVars, [string[]]$Rest)
  foreach ($k in $EnvVars.Keys) { Set-Item "env:$k" $EnvVars[$k] }
  & $P sql profiles.db @Rest 2>&1
  foreach ($k in $EnvVars.Keys) { Remove-Item "env:$k" }
}
$Pages = @{PLATODB_PAGES = '1'}
$Handle = 'SELECT JSON_VALUE(doc, ''$.name'') FROM profiles ' +
  'WHERE JSON_VALUE(doc, ''$.handle'') = ''raan4242'''
$City = 'SELECT count(*) FROM profiles ' +
  'WHERE JSON_VALUE(doc, ''$.city'') = ''Tartu'''
$Kinds = 'SELECT jt.kind, count(*) FROM profiles p, JSON_TABLE(p.doc, ' +
  '''$.links[*]'' COLUMNS (kind text PATH ''$.kind'')) AS jt ' +
  'GROUP BY jt.kind'
$Mastodon = 'SELECT count(*) FROM profiles ' +
  'WHERE JSON_EXISTS(doc, ''$.links ? (@.kind == "mastodon")'')'
$Country = 'SELECT c.country, count(*) FROM profiles p JOIN cities c ' +
  'ON c.name = JSON_VALUE(p.doc, ''$.city'') GROUP BY c.country'

Write-Output '-- 100,000 profiles'
& $App profiles.db 100000 profiles-sqlite.sql profiles-pg.tsv; Check
& $P check profiles.db | Select-Object -Last 1
Write-Output '-- by path, no index'
Sql @{} "EXPLAIN QUERY PLAN $Handle"
Sql $Pages $Handle
Sql @{} "EXPLAIN $Handle" | Where-Object { $_ -notmatch '^\.reg' }
Sql $Pages $City
Write-Output '-- arrays: JSON_TABLE and JSON_EXISTS'
Sql @{} "EXPLAIN QUERY PLAN $Kinds"
Sql $Pages $Kinds
Sql $Pages $Mastodon
Write-Output '-- a path index on each path'
Sql @{} ('CREATE INDEX profiles_handle ON profiles ' +
  '(JSON_VALUE(doc, ''$.handle''))')
Sql @{} ('CREATE INDEX profiles_city ON profiles ' +
  '(JSON_VALUE(doc, ''$.city''))')
& $P check profiles.db | Select-Object -Last 3
Sql @{} "EXPLAIN QUERY PLAN $Handle"
Sql $Pages $Handle
Sql @{} "EXPLAIN $Handle" | Where-Object { $_ -notmatch '^\.reg' }
Sql @{} "EXPLAIN QUERY PLAN $City"
Sql $Pages $City
Write-Output '-- ANALYZE: the statistics of an indexed path'
Sql @{} 'ANALYZE'
Sql @{} ('SELECT col, nulls, distinct_values, common_values, ' +
  'common_counts FROM platodb_stat WHERE col <> ''id''')
Sql @{} "EXPLAIN ANALYZE $City"
Write-Output '-- a write keeps the path indexes in step'
Sql @{} ('UPDATE profiles SET doc = ''{"handle": "raan4242", ' +
  '"name": "Raan", "city": "Tartu", "age": 30}'' WHERE id = 4242')
Sql @{} $City
& $P check profiles.db | Select-String 'index'
Write-Output '-- a document and a table, in one statement'
Sql @{} 'CREATE TABLE cities (name text PRIMARY KEY, country text)'
Sql @{} ('INSERT INTO cities VALUES (''Pune'', ''India''), ' +
  '(''Lisbon'', ''Portugal''), (''Austin'', ''USA''), ' +
  '(''Nairobi'', ''Kenya''), (''Osaka'', ''Japan''), ' +
  '(''Recife'', ''Brazil''), (''Cork'', ''Ireland''), ' +
  '(''Tartu'', ''Estonia'')')
Sql @{} "EXPLAIN QUERY PLAN $Country"
Sql $Pages "$Country ORDER BY 2 DESC"
& $P check profiles.db | Select-Object -Last 1
Write-Output '-- shredded: the same profiles as rows of two tables'
Sql @{} ('CREATE TABLE people (id int PRIMARY KEY, handle text, ' +
  'name text, city text, age int)')
Sql @{} ('INSERT INTO people SELECT id, JSON_VALUE(doc, ''$.handle''), ' +
  'JSON_VALUE(doc, ''$.name''), JSON_VALUE(doc, ''$.city''), ' +
  'JSON_VALUE(doc, ''$.age'' RETURNING int) FROM profiles')
& $P check profiles.db | Select-Object -Last 1
Sql @{} ('CREATE TABLE links (id int, n int, kind text, url text, ' +
  'PRIMARY KEY (id, n))')
Sql @{} ('INSERT INTO links SELECT p.id, jt.n, jt.kind, jt.url ' +
  'FROM profiles p, JSON_TABLE(p.doc, ''$.links[*]'' COLUMNS ' +
  '(n FOR ORDINALITY, kind text PATH ''$.kind'', ' +
  'url text PATH ''$.url'')) AS jt')
& $P check profiles.db | Select-Object -Last 1
Sql $Pages 'SELECT count(*) FROM people WHERE city = ''Tartu'''
Sql $Pages 'SELECT kind, count(*) FROM links GROUP BY kind'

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
  Write-Output '== the same documents in SQLite, as its JSONB'
  $Db = Join-Path $Work 'profiles.sqlite'
  Get-Content (Join-Path $Work 'profiles-sqlite.sql') | & $env:SQLITE3 $Db
  function Sq([string]$q) { & $env:SQLITE3 $Db $q 2>&1 }
  function Steps([string]$q) {
    ".stats vmstep`n$q;" | & $env:SQLITE3 $Db | Select-Object -Last 1
  }
  Sq 'SELECT count(*), sum(length(json(doc))), sum(length(doc)) FROM profiles'
  Sq 'PRAGMA page_count'
  $H = 'SELECT doc ->> ''$.name'' FROM profiles ' +
    'WHERE doc ->> ''$.handle'' = ''raan4242'''
  $CT = 'SELECT count(*) FROM profiles WHERE doc ->> ''$.city'' = ''Tartu'''
  $K = 'SELECT l.value ->> ''$.kind'', count(*) FROM profiles p, ' +
    'json_each(p.doc, ''$.links'') AS l GROUP BY 1'
  foreach ($q in @($H, $CT, $K)) {
    Sq "EXPLAIN QUERY PLAN $q"
    Sq $q
    Steps $q
  }
  Sq 'CREATE INDEX profiles_handle ON profiles (doc ->> ''$.handle'')'
  Sq 'CREATE INDEX profiles_city ON profiles (doc ->> ''$.city'')'
  Sq 'PRAGMA page_count'
  foreach ($q in @($H, $CT)) {
    Sq "EXPLAIN QUERY PLAN $q"
    Steps $q
  }
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
