# Chapter 14 in PowerShell: the users app's 1,000 users, the Pune query
# before and after an index, index_seek against its reference program, a
# covering index, 2,000 posts and the posts of one author through an
# index, what each index costs a write, constraints, ORDER BY in memory
# and spilled, GROUP BY, an UPDATE of the key, and platodb check on every
# index. Then the kill -9 loop with SQL and two indexes, the sqllogictest
# files (downloaded once into slt\, checked by SHA-256), and the
# conformance suite. With wasmtime on the PATH, the wasm32-wasip2 build
# runs the suite too, and its transcript must equal the native one. If
# SQLITE3 names a sqlite3 shell, the same statements in SQLite.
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
$Pune = "SELECT name FROM users WHERE city = 'Pune'"
$By42 = 'SELECT id, title FROM posts WHERE author = 42'

Write-Output "-- 1,000 users (chapter 13's users app)"
& $App app.db users.sql | Select-Object -Last 1; Check
Write-Output '-- the Pune query without an index, then with one'
Sql @{PLATODB_PAGES = '1'} $Pune | Select-Object -Last 1
Sql @{} 'CREATE INDEX users_city ON users (city)'
Sql @{} "EXPLAIN $Pune"
Sql @{PLATODB_PAGES = '1'} $Pune | Select-Object -Last 1
Write-Output '-- index_seek as its reference program'
Sql @{PLATODB_REFERENCE = '1'} "EXPLAIN $Pune" | Select-Object -Last 10
Sql @{PLATODB_PAGES = '1'; PLATODB_REFERENCE = '1'} $Pune |
  Select-Object -Last 1
Write-Output '-- a covering index'
Sql @{} 'CREATE INDEX users_city_name ON users (city, name)'
Sql @{} "EXPLAIN $Pune" | Select-Object -Last 9
Sql @{PLATODB_PAGES = '1'} $Pune | Select-Object -Last 1
Write-Output '-- 2,000 posts, and the posts of author 42'
Get-Content (Join-Path $Here 'posts.sql') | & $P sql app.db 2>&1
Sql @{PLATODB_PAGES = '1'} $By42 | Select-Object -Last 1
Sql @{} 'CREATE INDEX posts_author ON posts (author)'
Sql @{PLATODB_PAGES = '1'} $By42 | Select-Object -Last 4
Write-Output '-- what each index costs a write'
Sql @{} "INSERT INTO posts VALUES (2001, 42, 'one more', 0)"
Sql @{} 'CREATE INDEX posts_likes ON posts (likes)'
Sql @{} "INSERT INTO posts VALUES (2002, 42, 'and another', 0)"
Sql @{} "UPDATE posts SET title = 'edited' WHERE id = 2002"
Sql @{} 'UPDATE posts SET likes = likes + 1 WHERE id = 2002'
Sql @{} 'EXPLAIN UPDATE posts SET likes = likes + 1 WHERE id = 2002' |
  Where-Object { $_ -notmatch '^\.reg' }
Sql @{} 'DELETE FROM posts WHERE id > 2000'
Write-Output '-- constraints'
Get-Content (Join-Path $Here 'constraints.sql') | & $P sql app.db 2>&1
Write-Output '-- ORDER BY and LIMIT: the sorter in memory, then spilled'
$Ord = 'SELECT name, city FROM users ORDER BY city DESC, name LIMIT 4'
Sql @{} $Ord
Sql @{PLATODB_SORT_MEM = '16384'} $Ord
Sql @{PLATODB_SORT_MEM = '16384'} 'SELECT title FROM posts ORDER BY title' |
  Select-Object -Last 1
Write-Output '-- GROUP BY and aggregates'
Sql @{} ('SELECT city, count(*), min(name), max(name) FROM users ' +
  'GROUP BY city ORDER BY 2 DESC, city LIMIT 5')
Sql @{} ('SELECT author, count(*), sum(likes), avg(likes) FROM posts ' +
  'WHERE author = 42 GROUP BY author')
Write-Output '-- an UPDATE of the key, through the index it changes'
Sql @{} "UPDATE users SET id = id + 1000 WHERE city = 'Pune'"
Sql @{} "SELECT count(*), min(id) FROM users WHERE city = 'Pune'"
Write-Output '-- every index against its table'
& $P check app.db | Select-Object -Last 6

Write-Output '== kill -9 during SQL writes to a table with two indexes'
$Kills = if ($env:KILLS) { $env:KILLS } else { '100' }
& $P init crash.db | Out-Null
& $P debug sqlcrash crash.db "kills=$Kills"; Check
& $P check crash.db | Select-Object -Last 3

Write-Output '== sqllogictest: three files of the index/ suite'
$Slt = Join-Path $Here 'slt'
New-Item -ItemType Directory -Force $Slt | Out-Null
$Base = 'https://raw.githubusercontent.com/gregrahn/sqllogictest/' +
  'c93ac416f05635ff5cc490009add936d9753d01d/test/index'
$Want = [ordered]@{
  'delete/1'   = 'd9589860a9111f5abca7027c1b41fdcbc268d129748e788cd612905f09bce008'
  'orderby/10' = '803eaa3197d04e871be2b9be9763d3e1a64d2bfd4358852a5425b36dfe36165d'
  'between/1'  = '1303814093ce3643286131731bb8d88877959ef5d61832bec329273476809256'
}
$Files = @()
foreach ($d in $Want.Keys) {
  $name = ($d -replace '/', '_') + '.test'
  $f = Join-Path $Slt $name
  if (-not (Test-Path $f)) {
    try { Invoke-WebRequest "$Base/$d/slt_good_0.test" -OutFile $f } catch {}
  }
  if ((Test-Path $f) -and
      (Get-FileHash -Algorithm SHA256 $f).Hash.ToLower() -eq $Want[$d]) {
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
  Write-Output '== the same statements in SQLite'
  $Db = Join-Path $Work 'users.sqlite'
  Get-Content (Join-Path $Work 'users.sql') | & $env:SQLITE3 $Db
  function Steps([string]$q) {
    ".stats vmstep`n$q;" | & $env:SQLITE3 $Db | Select-Object -Last 1
  }
  Steps $Pune
  & $env:SQLITE3 $Db 'CREATE INDEX users_city ON users (city)'
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $Pune"
  & $env:SQLITE3 $Db "EXPLAIN $Pune"
  Steps $Pune
  & $env:SQLITE3 $Db 'CREATE INDEX users_city_name ON users (city, name)'
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $Pune"
  Steps $Pune
  (Get-Content (Join-Path $Here 'posts.sql')) -replace
    'int PRIMARY KEY', 'INTEGER PRIMARY KEY' | & $env:SQLITE3 $Db
  Steps $By42
  & $env:SQLITE3 $Db 'CREATE INDEX posts_author ON posts (author)'
  & $env:SQLITE3 $Db "EXPLAIN QUERY PLAN $By42"
  Steps $By42
  (Get-Content (Join-Path $Here 'constraints.sql')) -replace
    'int PRIMARY KEY', 'INTEGER PRIMARY KEY' | & $env:SQLITE3 $Db 2>&1
} else {
  Write-Output 'SQLITE3 is not set: the SQLite comparison is skipped (README.md)'
}
