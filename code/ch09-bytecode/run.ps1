# Chapter 9 in PowerShell: the VM's tests with their counts, then the
# chapter's story on a file of 10,000 sessions (assemble, run, trace,
# write, a failed transaction, disassemble-reassemble-compare). The output
# is the same as run.sh's native story.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
cargo build -q --locked --release -p platodb-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
Write-Output '== round trips and damaged programs'
cargo test -q --locked --release -p platodb-vm --test roundtrip -- `
  --nocapture --test-threads=1; Check
Write-Output '== conformance cases'
cargo test -q --locked --release -p platodb-vm --test conformance -- `
  --nocapture; Check
$P = Join-Path (Get-Location) 'target\release\platodb.exe'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Set-Location $Work
Copy-Item (Join-Path $Here '*.pasm') .
# Errors are part of the story: platodb prints them on stderr.
function Pl { & $P @args 2>&1 | ForEach-Object { "$_" } }
Write-Output '== the story, native build'
Pl init social.db
Pl debug load social.db 10000 | Select-Object -First 1
foreach ($p in 'scan', 'insert', 'rotate', 'add') { Pl asm "$p.pasm" }
Write-Output "-- run scan: tokens from 'Qa' to 'Qb', expiring before 2026-12-05"
Pl run social.db scan.pbc "'Qa'" "'Qb'" ts:1796428800000000
Write-Output '-- the same, traced (PLATODB_TRACE=vm)'
$env:PLATODB_TRACE = 'vm'
Pl run social.db scan.pbc "'Qa'" "'Qb'" ts:1796428800000000
Remove-Item Env:PLATODB_TRACE
Write-Output "-- run scan: tokens from 'Q' to 'R', expiring before 2026-12-03"
Pl run social.db scan.pbc "'Q'" "'R'" ts:1796256000000000
Write-Output '-- insert a session, then the same token again'
Pl run social.db insert.pbc "'Qa-new-session-000001'" 42 ts:1796515200000000
Pl run social.db insert.pbc "'Qa-new-session-000001'" 43 ts:1796515200000000
Write-Output '-- rotate to a token that is taken: rolled back'
Pl run social.db rotate.pbc "'Qa-new-session-000001'" "'QaZ_4Y7kvR2OljSc6BiXEs'"
Pl kv get social.db Qa-new-session-000001
Write-Output '-- rotate to a free token'
Pl run social.db rotate.pbc "'Qa-new-session-000001'" "'Qa-new-session-000002'"
Pl kv scan social.db from=Qa to=Qb
Pl check social.db | Select-Object -Last 1
Write-Output '-- disassemble, reassemble, compare'
& $P disasm scan.pbc | Set-Content -Encoding ascii again.pasm; Check
Pl asm again.pasm again.pbc
$a = [IO.File]::ReadAllBytes((Join-Path $Work 'scan.pbc'))
$b = [IO.File]::ReadAllBytes((Join-Path $Work 'again.pbc'))
if ([Linq.Enumerable]::SequenceEqual($a, $b)) {
  Write-Output 'scan.pbc and again.pbc are identical'
} else { Write-Output 'scan.pbc and again.pbc differ'; exit 1 }
Pl run social.db add.pbc 40 2
