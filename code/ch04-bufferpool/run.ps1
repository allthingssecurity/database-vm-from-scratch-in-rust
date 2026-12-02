# Chapter 4 in PowerShell: the pager and the buffer pool. A traced look at
# reads, evictions and write-backs; a damaged page caught on its way in;
# LRU, CLOCK and 2Q on a skewed workload, with and without scans; and the
# memory a pool costs, natively and in WebAssembly. All counts, no times.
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
& $P init small.db | Out-Null; Check
Write-Output '== six new pages through a pool of two frames (PLATODB_TRACE=pager)'
$env:PLATODB_TRACE = 'pager'
& $P debug grow small.db 6 frames=2 2>&1 | ForEach-Object { "$_" }; Check
Write-Output '== five lookups, two frames, LRU'
& $P debug cache small.db frames=2 lookups=5 policy=lru 2>&1 |
    ForEach-Object { "$_" }
Check
Remove-Item Env:\PLATODB_TRACE
Write-Output '== one flipped bit in page 2'
& $P debug flip small.db 8292; Check
& $P debug pages small.db 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) { Write-Output "exit status $LASTEXITCODE" }
Write-Output '== a file of 10,000 pages (40 MB)'
& $P init big.db | Out-Null; Check
& $P debug grow big.db 10000; Check
Write-Output '== a skewed workload: 1,000,000 lookups, 500 frames (5% of the file)'
& $P debug cache big.db; Check
Write-Output '== 100 frames (1%)'
& $P debug cache big.db frames=100 lookups=200000; Check
Write-Output '== 2,000 frames (20%)'
& $P debug cache big.db frames=2000 lookups=200000; Check
Write-Output '== the same, with a full scan every 2,000 lookups'
& $P debug cache big.db frames=2000 lookups=200000 scans=100; Check
Write-Output '== the same, the scans reading each page once'
& $P debug cache big.db frames=2000 lookups=200000 scans=100 once=yes; Check
Write-Output '== memory of a pool of 512 frames (the default)'
& $P debug memory 512; Check
Write-Output '== the same in WebAssembly (wasm32-wasip2, wasmtime)'
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
    Set-Location (Join-Path $Here '..\platodb')
    cargo build -q --locked --release -p platodb-cli --target wasm32-wasip2
    Check
    $W = 'target\wasm32-wasip2\release\platodb.wasm'
    wasmtime run $W debug memory 512; Check
    Write-Output '== a pool of 16,384 frames (64 MiB) in WebAssembly'
    wasmtime run $W debug memory 16384; Check
} else {
    Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}
exit 0
