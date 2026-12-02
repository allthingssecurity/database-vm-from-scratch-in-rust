# Chapter 5 in PowerShell: the B+tree. The kv commands; a leaf page byte by
# byte; a small tree drawn; overflow pages and the free list; a million
# sessions in random and in sorted order, with and without the two split
# choices; deleting 90%; the model test with millions of operations; and,
# if a sqlite3 with dbstat is found ($env:SQLITE3 or sqlite3 on the PATH),
# SQLite with the same keys. Last, the wasm build writes the same file.
# All counts, no times.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
cargo build -q --locked --release -p platodb-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$P = Join-Path (Get-Location) 'target\release\platodb.exe'
$Work = Join-Path $Here 'work'
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Set-Location $Work
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }

Write-Output '== kv put, get, scan, del'
& $P init kv.db | Out-Null; Check
& $P kv put kv.db 2 20; Check
& $P kv put kv.db 1 10 "'one'"; Check
& $P kv put kv.db 3 30; Check
& $P kv get kv.db 1; Check
& $P kv scan kv.db; Check
& $P kv scan kv.db from=2 reverse=yes; Check
& $P kv del kv.db 2; Check
& $P kv scan kv.db; Check
Write-Output '== the leaf page after the three puts (conformance/store/leaf.txt)'
& $P init leaf.db | Out-Null; Check
& $P kv put leaf.db 2 20 | Out-Null; Check
& $P kv put leaf.db 1 10 "'one'" | Out-Null; Check
& $P kv put leaf.db 3 30 | Out-Null; Check
& $P debug dump leaf.db 4096 32; Check
& $P debug dump leaf.db 8160 32; Check

Write-Output '== 400 sessions: a tree of two levels'
& $P init small.db | Out-Null; Check
& $P debug load small.db 400; Check
& $P debug tree small.db show=2; Check

Write-Output '== a value of 100,000 bytes: overflow pages, then the free list'
& $P init blob.db | Out-Null; Check
& $P kv put blob.db alice 1; Check
& $P debug blob blob.db photo 100000; Check
& $P kv scan blob.db; Check
& $P debug check blob.db; Check
& $P kv del blob.db photo; Check
& $P debug check blob.db; Check
& $P debug blob blob.db photo2 20000; Check
& $P debug check blob.db; Check

Write-Output '== 1,000,000 sessions in random order'
& $P init random.db | Out-Null; Check
& $P debug load random.db 1000000; Check
& $P debug tree random.db; Check
& $P debug check random.db; Check
Write-Output '== the same without suffix truncation'
& $P init full-seps.db | Out-Null; Check
& $P debug load full-seps.db 1000000 truncate=no; Check
& $P debug tree full-seps.db; Check
Write-Output '== the same keys in sorted order'
& $P init sorted.db | Out-Null; Check
& $P debug load sorted.db 1000000 order=sorted; Check
& $P debug tree sorted.db; Check
Write-Output '== sorted, every split at the middle'
& $P init half.db | Out-Null; Check
& $P debug load half.db 1000000 order=sorted split=half; Check
& $P debug tree half.db; Check
Write-Output '== delete 90% of random.db, then put 500,000 new sessions'
Copy-Item random.db deleted.db
& $P debug delete deleted.db 1000000 90; Check
& $P debug tree deleted.db; Check
& $P debug check deleted.db; Check
& $P debug load deleted.db 500000 seed=2; Check
& $P debug tree deleted.db; Check
& $P debug check deleted.db; Check

Write-Output '== the model test: 2,000,000 operations against BTreeMap'
Set-Location (Join-Path $Here '..\platodb')
$env:PLATODB_OPS = '2000000'
cargo test -q --locked --release -p platodb-store --test model -- `
    --nocapture random
Check
Remove-Item Env:\PLATODB_OPS
cargo test -q --locked --release -p platodb-store --test damaged -- `
    --nocapture
Check
Set-Location $Work

Write-Output '== SQLite with the same keys'
$SQ = if ($env:SQLITE3) { $env:SQLITE3 } else { 'sqlite3' }
$HasDbstat = $false
if (Get-Command $SQ -ErrorAction SilentlyContinue) {
    & $SQ ':memory:' 'SELECT count(*) FROM dbstat' 2>$null | Out-Null
    $HasDbstat = ($LASTEXITCODE -eq 0)
}
if ($HasDbstat) {
    & $SQ ':memory:' "SELECT 'sqlite ' || sqlite_version()"
    $T = 'CREATE TABLE sessions(token TEXT PRIMARY KEY, user INTEGER, ' +
        'expires INTEGER) WITHOUT ROWID;'
    & $P debug sessions 1000000 | Set-Content -Encoding ascii random.sql
    & $P debug sessions 1000000 order=sorted |
        Set-Content -Encoding ascii sorted.sql
    & $P debug sessions 1000000 delete=90 |
        Set-Content -Encoding ascii delete.sql
    Write-Output '-- WITHOUT ROWID, random order'
    & $SQ sq-random.db $T
    & $SQ sq-random.db '.read random.sql'
    & $SQ sq-random.db '.read ../dbstat.sql'
    Write-Output '-- WITHOUT ROWID, sorted order'
    & $SQ sq-sorted.db $T
    & $SQ sq-sorted.db '.read sorted.sql'
    & $SQ sq-sorted.db '.read ../dbstat.sql'
    Write-Output '-- a rowid table with a UNIQUE token, random order'
    & $SQ sq-rowid.db ('CREATE TABLE sessions(token TEXT UNIQUE, ' +
        'user INTEGER, expires INTEGER);')
    & $SQ sq-rowid.db '.read random.sql'
    & $SQ sq-rowid.db '.read ../dbstat.sql'
    Write-Output '-- WITHOUT ROWID, random order, then 90% deleted'
    Copy-Item sq-random.db sq-deleted.db
    & $SQ sq-deleted.db '.read delete.sql'
    & $SQ sq-deleted.db '.read ../dbstat.sql'
    Write-Output '-- a value of 100,000 bytes'
    & $SQ sq-blob.db ('CREATE TABLE kv(k TEXT PRIMARY KEY, v BLOB) ' +
        "WITHOUT ROWID; INSERT INTO kv VALUES('photo', zeroblob(100000));")
    & $SQ sq-blob.db '.read ../dbstat.sql'
} else {
    Write-Output 'no sqlite3 with dbstat: skipped (set SQLITE3, see README.md)'
}

Write-Output '== the file for the other OSes: 20,000 sessions, half deleted, a blob'
& $P init interchange.db | Out-Null; Check
& $P debug load interchange.db 20000 | Out-Null; Check
& $P debug delete interchange.db 20000 50 | Out-Null; Check
& $P debug blob interchange.db photo 100000 | Out-Null; Check
& $P debug check interchange.db; Check
Write-Output '== the same, written by the wasm build (wasm32-wasip2, wasmtime)'
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
    Set-Location (Join-Path $Here '..\platodb')
    cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
    Check
    $W = Join-Path (Get-Location) 'target\wasm32-wasip2\release\platodb.wasm'
    Set-Location $Work
    wasmtime run --dir . $W init wasm-tree.db | Out-Null; Check
    wasmtime run --dir . $W debug load wasm-tree.db 20000 | Out-Null; Check
    wasmtime run --dir . $W debug delete wasm-tree.db 20000 50 | Out-Null
    Check
    wasmtime run --dir . $W debug blob wasm-tree.db photo 100000 | Out-Null
    Check
    if ((Get-FileHash interchange.db).Hash -eq (Get-FileHash wasm-tree.db).Hash) {
        Write-Output 'interchange.db and wasm-tree.db are identical'
    } else {
        Write-Output 'interchange.db and wasm-tree.db differ'
        exit 1
    }
} else {
    Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}
exit 0
