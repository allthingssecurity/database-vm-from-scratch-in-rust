# Chapter 8 in PowerShell: the sync tests with their counts, the first
# write after opening, and 300 commits in each sync mode (on Windows every
# mode but off is FlushFileBuffers).
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
cargo build -q --locked --release -p platodb-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
Write-Output '== the sync tests'
cargo test -q --locked --release -p platodb-store --test sync -- --nocapture; Check
$P = Join-Path (Get-Location) 'target\release\platodb.exe'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Set-Location $Work
Write-Output '== the first write after opening'
& $P init t.db; Check
& $P kv put t.db 1 "'one'"; Check
$env:PLATODB_TRACE = 'wal,txn'
& $P kv put t.db 2 "'two'"; Check
Remove-Item Env:PLATODB_TRACE
Write-Output '== 300 commits in each sync mode'
foreach ($mode in 'full', 'barrier', 'fsync', 'off') {
  Remove-Item -ErrorAction SilentlyContinue c.db, c.db-wal
  & $P init c.db | Out-Null; Check
  $env:PLATODB_SYNC = $mode
  & $P debug commits c.db 300; Check
  Remove-Item Env:PLATODB_SYNC
}
