# Chapter 7 in PowerShell: the Hermitage isolation tests as separate
# processes (and on SQLite if $env:SQLITE3 names a sqlite3 shell). The
# locks themselves (LockFileEx) are tested by build.ps1: the transaction
# tests open two connections on one file, in threads and in processes.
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

Write-Output '== Hermitage: two or three processes per test'
if ($env:SQLITE3) {
  & $P debug hermitage hermitage "sqlite=$env:SQLITE3"; Check
} else {
  & $P debug hermitage hermitage; Check
}
