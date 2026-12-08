# Chapter 23 in PowerShell: the JIT, the group table and the top-N
# sorter, in counts (run.sh says what each step shows). WORK names the
# folder for the files (work\ here). The browser part is run.sh's only.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
Remove-Item -Recurse -Force $Work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Work | Out-Null
cargo build -q --locked --release -p platodb-cli
Check
Copy-Item (Join-Path $T 'platodb.exe') (Join-Path $Work 'platodb-without-jit.exe')
cargo build -q --locked --release -p platodb-cli -p platodb-conformance --features jit
Check
cargo build -q --locked --release -p platodb --example social --example lineitem
Check
cargo build -q --locked --release -p platodb-jit --example diff --example wat --example cost
Check
$P = Join-Path $T 'platodb.exe'
$Ex = Join-Path $T 'examples'
Set-Location $Work
Copy-Item (Join-Path $Here 'sum.pasm') .
function Env-Run($vars, [scriptblock]$cmd) {
  $old = @{}
  foreach ($k in $vars.Keys) { $old[$k] = [Environment]::GetEnvironmentVariable($k); Set-Item "env:$k" $vars[$k] }
  try { & $cmd 2>&1 } finally {
    foreach ($k in $vars.Keys) {
      if ($null -eq $old[$k]) { Remove-Item "env:$k" -ErrorAction SilentlyContinue } else { Set-Item "env:$k" $old[$k] }
    }
  }
}

'== platodb with the JIT'
& $P --version
'== sum.pasm: interpreted, then compiled'
& $P init sum.db
Env-Run @{PLATODB_JIT='off'} { & $P run sum.db sum.pasm }
Env-Run @{PLATODB_JIT='always'; PLATODB_TRACE='jit'} { & $P run sum.db sum.pasm }
'-- fuel for 1,000 instructions, both ways'
Env-Run @{PLATODB_JIT='off'; PLATODB_FUEL='1000'} { & $P run sum.db sum.pasm }
Env-Run @{PLATODB_JIT='always'; PLATODB_FUEL='1000'} { & $P run sum.db sum.pasm }
'== the WebAssembly the JIT wrote for sum.pasm (sum.wat)'
& (Join-Path $Ex 'wat.exe') sum.pasm | Set-Content sum.wat
Get-Content sum.wat -TotalCount 1

'== the conformance suite, interpreted, then compiled'
$Suite = Join-Path $T 'platodb-conformance.exe'
Env-Run @{PLATODB_JIT='off'} { & $Suite (Join-Path $C 'conformance') --transcript suite-off.txt } | Select-Object -Last 3
Env-Run @{PLATODB_JIT='always'} { & $Suite (Join-Path $C 'conformance') --transcript suite-jit.txt } | Select-Object -Last 3
if ((Get-FileHash suite-off.txt).Hash -eq (Get-FileHash suite-jit.txt).Hash) {
  'interpreted and compiled: the same bytes'
}

'== 10,000 random programs, interpreted and compiled'
& (Join-Path $Ex 'diff.exe') 10000 23

'== lineitem: Q1 and Q6 derived from TPC-H (chapter 19)'
& (Join-Path $Ex 'lineitem.exe') lineitem.db 150000 . 2>&1 | Select-Object -Last 2
Remove-Item lineitem.tsv -ErrorAction SilentlyContinue
$Tpch = Get-Content (Join-Path $Here '..\ch19-columns\tpch.sql') | Where-Object { $_ -notmatch '^--' }
function Tpch {
  foreach ($q in $Tpch) {
    & $P sql lineitem.db "EXPLAIN QUERY PLAN $q" 2>&1
    "-- chapter 19's plan (PLATODB_DISABLE=hashagg), interpreted"
    Env-Run @{PLATODB_DISABLE='hashagg'; PLATODB_JIT='off'; PLATODB_PAGES='1'} { & $P sql lineitem.db $q } | Select-Object -Last 1
    '-- this plan, interpreted'
    $off = Env-Run @{PLATODB_JIT='off'; PLATODB_PAGES='1'} { & $P sql lineitem.db $q }
    $off | Select-Object -Last 1
    '-- this plan, compiled after 40,000 instructions (the default)'
    $jit = Env-Run @{PLATODB_TRACE='jit'; PLATODB_PAGES='1'} { & $P sql lineitem.db $q }
    $jit | Where-Object { "$_" -notmatch '^\(|^columns' }
    $a = ($off | Where-Object { "$_" -match '^\(' }) -join "`n"
    $b = ($jit | Where-Object { "$_" -match '^\(' }) -join "`n"
    if ($a -eq $b) { 'the same rows, bit for bit' }
  }
}
'-- on the rows'
Tpch
& $P sql lineitem.db 'ALTER TABLE lineitem SET (layout = columnar)' 2>&1
'-- on the column copy'
Tpch
"-- Q1's program, assembled from EXPLAIN: what compiling it takes"
& $P sql lineitem.db "EXPLAIN $($Tpch[0])" 2>&1 | Set-Content q1.pasm
& (Join-Path $Ex 'cost.exe') sum.pasm q1.pasm

'== the top three texts of this week (chapter 19), social example'
& (Join-Path $Ex 'social.exe') social.db 100000 . 2>&1 | Out-Null
Remove-Item *.tsv -ErrorAction SilentlyContinue
$Q = (Get-Content (Join-Path $Here '..\ch19-columns\analytics.sql') | Where-Object { $_ -notmatch '^--' })[3]
& $P sql social.db "EXPLAIN QUERY PLAN $Q" 2>&1
foreach ($d in @('hashagg,topn', 'hashagg', 'topn', '')) {
  "-- PLATODB_DISABLE=$d"
  Env-Run @{PLATODB_DISABLE=$d; PLATODB_JIT='off'; PLATODB_PAGES='1'} { & $P sql social.db $Q } | Select-Object -Last 1
}

'== the command line''s size, without and with the JIT'
(Get-Item platodb-without-jit.exe).Length
(Get-Item $P).Length
