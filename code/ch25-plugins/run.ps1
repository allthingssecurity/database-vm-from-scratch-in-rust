# Chapter 25 on your own machine, in PowerShell: the pipeline plugin on
# the social app (10,000 users), the same question in SQL, the plugins
# that misbehave, platodb check afterwards, and the conformance suite
# interpreted and compiled. Counts only. WORK names the folder for the
# files (default: work\ here). The counting at the end of run.sh (lines,
# unsafe blocks, sizes) uses Unix tools and is left out here.
$ErrorActionPreference = 'Stop'
$C = Resolve-Path (Join-Path $PSScriptRoot '..\platodb')
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $PSScriptRoot 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory -Path $Work | Out-Null
Set-Location $C
cargo build -q --locked --release -p platodb-cli -p platodb-conformance --features platodb-cli/plugin,jit
cargo build -q --locked --release -p platodb --example social
Push-Location (Join-Path $PSScriptRoot 'plugins')
cargo build -q --locked --release --target wasm32-unknown-unknown
Pop-Location
$W = Join-Path $PSScriptRoot 'plugins\target\wasm32-unknown-unknown\release'
foreach ($p in 'pipeline', 'spin', 'snoop', 'hog', 'liar') {
  Copy-Item (Join-Path $W "$p.wasm") $Work
}
$P = Join-Path $T 'platodb.exe'
Set-Location $Work
$env:PLATODB_JIT = 'off'
$ErrorActionPreference = 'Continue'

Write-Output '== the social app, 10,000 users'
& (Join-Path $T 'examples\social.exe') social.db 10000 2>&1 | Select-Object -Last 1
$Q = "users | where id = 42 | follow follows | where city = 'Pune' | select name, city"
Write-Output '== a pipeline: its program'
& $P plugin explain social.db pipeline.wasm $Q
Write-Output '== run, with what the plugin was shown and what it cost'
$env:PLATODB_TRACE = 'plugin'
& $P plugin social.db pipeline.wasm $Q 2>&1
Remove-Item Env:PLATODB_TRACE
Write-Output '== the same question in SQL'
& $P sql social.db "SELECT g.name, g.city FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 42)-[IS follows]->(x) COLUMNS (x.name AS name, x.city AS city)) g WHERE g.city = 'Pune'" 2>&1
Write-Output '== plugins that misbehave'
foreach ($p in 'spin', 'snoop', 'hog') {
  & $P plugin social.db "$p.wasm" "users | where city = 'Pune'" 2>&1
}
foreach ($r in 'wipe', 'tokens', 'peek') {
  & $P plugin social.db liar.wasm $r 2>&1
}
Write-Output '-- the database after them'
& $P check social.db 2>&1 | Select-Object -Last 1
& $P plugin social.db pipeline.wasm $Q 2>&1

Write-Output '== the conformance suite, interpreted, then compiled'
$Conf = Join-Path $T 'platodb-conformance.exe'
$env:PLATODB_JIT = 'off'
& $Conf (Join-Path $C 'conformance') --transcript suite-off.txt | Select-Object -Last 3
$env:PLATODB_JIT = 'always'
& $Conf (Join-Path $C 'conformance') --transcript suite-jit.txt | Select-Object -Last 3
if ((Get-FileHash suite-off.txt).Hash -eq (Get-FileHash suite-jit.txt).Hash) {
  Write-Output 'interpreted and compiled: the same lines'
}
