# Chapter 11 in PowerShell: the verifier's verdicts on this chapter's
# programs, the hostile ones run without it (PLATODB_VERIFY=off), fuel
# stopping a program that never ends, the checks of a run both ways,
# stored programs, the conformance suite, and the verifier on 10,000
# damaged and 10,000 random programs. With wasmtime on the PATH, the
# wasm32-wasip2 build runs the suite and the verdicts too, and their
# outputs must equal the native ones byte for byte.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli -p platodb-conformance
Check
$T = Join-Path $C 'target\release'
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
$Conf = Join-Path $T 'platodb-conformance.exe'
$P = Join-Path $T 'platodb.exe'
Copy-Item (Join-Path $Here '*.pasm') $Work
Copy-Item (Join-Path $C '..\ch09-bytecode\*.pasm') $Work
Set-Location $Work
$Session = "'QaZ_4Y7kvR2OljSc6BiXEs'"

Write-Output "-- the verifier's verdicts"
& $P verify peek.pasm sneak.pasm spin.pasm grow.pasm count.pasm `
  orders.pasm del.pasm scan.pasm insert.pasm rotate.pasm add.pasm
& $P init social.db
& $P debug load social.db 10000 | Select-Object -First 1

Write-Output '-- the hostile programs, without the verifier'
$env:PLATODB_VERIFY = 'off'
& $P run social.db peek.pasm $Session false
& $P run social.db peek.pasm $Session true
& $P run social.db sneak.pasm ts:1796428800000000
$env:PLATODB_FUEL = '1000000'
& $P run social.db spin.pasm "'nobody'"
Remove-Item Env:PLATODB_FUEL
Remove-Item Env:PLATODB_VERIFY

Write-Output '-- fuel: grow, verified, on ten orders'
& $P init orders.db
& $P run orders.db orders.pasm; Check
$env:PLATODB_FUEL = '100000'
& $P run orders.db grow.pasm
Remove-Item Env:PLATODB_FUEL
& $P kv scan orders.db | Select-Object -Last 2

Write-Output '-- a value read after its key was deleted'
& $P init d.db
& $P run d.db del.pasm; Check

Write-Output '-- the checks of a run, unverified (off) and verified (on)'
$env:PLATODB_TRACE = 'stats'
foreach ($v in 'off', 'on') {
  $env:PLATODB_VERIFY = $v
  & $P run social.db scan.pasm "'Q'" "'R'" ts:1796256000000000 |
    Select-Object -Last 1
}
foreach ($v in 'off', 'on') {
  $env:PLATODB_VERIFY = $v
  & $P run social.db insert.pasm "'Qa-new-session-00000$v'" 42 `
    ts:1796515200000000
}
foreach ($v in 'off', 'on') {
  $env:PLATODB_VERIFY = $v
  & $P run social.db rotate.pasm "'Qa-new-session-00000$v'" `
    "'Qa-new-session-00001$v'"
}
Remove-Item Env:PLATODB_TRACE
Remove-Item Env:PLATODB_VERIFY

Write-Output '-- stored programs'
& $P store social.db scan.pasm count.pasm; Check
& $P call social.db count "'Q'"; Check
& $P debug plant social.db peek peek.pasm; Check
& $P programs social.db
& $P call social.db peek $Session true
& $P check social.db | Select-Object -Last 1

Write-Output '== the conformance suite'
& $Conf (Join-Path $C 'conformance') `
  --transcript (Join-Path $Work 'suite-native.txt'); Check
Write-Output '== the verifier on damaged and random programs'
Set-Location (Join-Path $C '..\ch09-bytecode')
& $Conf --verdicts (Join-Path $Work 'verdicts-native.txt') `
  insert.pasm rotate.pasm scan.pasm; Check

if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
  Write-Output '== the same two, wasm32-wasip2 build under wasmtime'
  Set-Location $C
  cargo build -q --locked --release --target wasm32-wasip2 `
    -p platodb-conformance
  Check
  $W = Join-Path $C 'target\wasm32-wasip2\release\platodb-conformance.wasm'
  wasmtime run --dir "$C\conformance::conformance" --dir "$Work::work" `
    $W conformance --transcript work/suite-wasm.txt
  Check
  Set-Location (Join-Path $C '..\ch09-bytecode')
  wasmtime run --dir . --dir "$Work::work" $W `
    --verdicts work/verdicts-wasm.txt insert.pasm rotate.pasm scan.pasm
  Check
  foreach ($f in 'suite', 'verdicts') {
    $a = [IO.File]::ReadAllBytes((Join-Path $Work "$f-native.txt"))
    $b = [IO.File]::ReadAllBytes((Join-Path $Work "$f-wasm.txt"))
    if ([Linq.Enumerable]::SequenceEqual($a, $b)) {
      Write-Output "${f}: native and wasm identical, $($a.Length) bytes"
    } else { Write-Output "${f}: native and wasm differ"; exit 1 }
  }
} else {
  Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}
