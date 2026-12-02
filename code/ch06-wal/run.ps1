# Chapter 6 in PowerShell: the write-ahead log. One put traced through the
# WAL; a writer killed (Stop-Process -Force is TerminateProcess) and the
# WAL it leaves; the kill loop (500 kills); the crash test on the
# fault-injecting Vfs with 2,000 rounds; a million sessions in one
# transaction; the file the wasm build writes. Counts only.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
cargo build -q --locked --release -p platodb-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$P = Join-Path (Get-Location) 'target\release\platodb.exe'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Set-Location $Work
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }

Write-Output '== one put, traced'
& $P init t.db; Check
$env:PLATODB_TRACE = 'wal'
& $P kv put t.db 1 10 "'one'"; Check
Remove-Item Env:PLATODB_TRACE
& $P inspect t.db | Select-Object -Last 3

Write-Output '== a writer killed with TerminateProcess, and the WAL it leaves'
& $P init k.db | Out-Null; Check
$w = Start-Process -FilePath $P -ArgumentList 'debug','writer','k.db' `
    -RedirectStandardOutput writer.log -PassThru -NoNewWindow
Start-Sleep -Seconds 1
Stop-Process -Id $w.Id -Force
$w.WaitForExit()
Get-Content writer.log | Select-Object -Last 2
& $P wal k.db; Check
& $P check k.db; Check

Write-Output '== the kill loop: 500 kills'
& $P init crashed.db | Out-Null; Check
& $P debug crash crashed.db kills=500; Check
& $P check crashed.db; Check

Write-Output '== the fault-injecting Vfs: 2,000 rounds of three crashes'
Set-Location (Join-Path $Here '..\platodb')
$env:PLATODB_CRASHES = '2000'
cargo test -q --locked --release -p platodb-store --test crash -- --nocapture
Check
Remove-Item Env:PLATODB_CRASHES
Set-Location $Work

Write-Output '== a million sessions in one transaction'
& $P init big.db | Out-Null; Check
& $P debug load big.db 1000000; Check
& $P check big.db; Check

Write-Output '== the file for the other OSes, and the same by the wasm build'
& $P init interchange.db | Out-Null; Check
& $P debug load interchange.db 20000 | Out-Null; Check
& $P debug delete interchange.db 20000 50 | Out-Null; Check
& $P debug blob interchange.db photo 100000 | Out-Null; Check
& $P check interchange.db; Check
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
    Set-Location (Join-Path $Here '..\platodb')
    cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
    Check
    $W = Join-Path (Get-Location) 'target\wasm32-wasip2\release\platodb.wasm'
    Set-Location $Work
    wasmtime run --dir . $W init wasm-wal.db | Out-Null; Check
    wasmtime run --dir . $W debug load wasm-wal.db 20000 | Out-Null; Check
    wasmtime run --dir . $W debug delete wasm-wal.db 20000 50 | Out-Null
    Check
    wasmtime run --dir . $W debug blob wasm-wal.db photo 100000 | Out-Null
    Check
    if ((Get-FileHash interchange.db).Hash -eq (Get-FileHash wasm-wal.db).Hash) {
        Write-Output 'interchange.db and wasm-wal.db are identical'
    } else {
        Write-Output 'interchange.db and wasm-wal.db differ'
        exit 1
    }
    Write-Output '-- the wasm build recovers the WAL the native kill loop left'
    Copy-Item crashed.db wasm-crashed.db
    Copy-Item crashed.db-wal wasm-crashed.db-wal
    wasmtime run --dir . $W check wasm-crashed.db; Check
} else {
    Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}
