# Chapter 10 in PowerShell: the conformance suite on the native build,
# what differs below the spec (--about, the maths library), and the host
# with the system's clock and with a fixed one. With wasmtime on the
# PATH, the wasm32-wasip2 build runs the suite too and its transcript
# must equal the native one byte for byte.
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

Write-Output '== the suite, native build'
& $Conf conformance --transcript (Join-Path $Work 'native.txt'); Check
& $Conf --about
& $Conf --libm (Join-Path $Work 'libm-native.txt'); Check

if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
  Write-Output '== the suite, wasm32-wasip2 build under wasmtime'
  cargo build -q --locked --release --target wasm32-wasip2 `
    -p platodb-cli -p platodb-conformance
  Check
  $W = Join-Path $C 'target\wasm32-wasip2\release'
  Push-Location $Work
  wasmtime run --dir "$C\conformance::conformance" --dir . `
    (Join-Path $W 'platodb-conformance.wasm') conformance `
    --transcript wasm.txt
  Check
  wasmtime run (Join-Path $W 'platodb-conformance.wasm') --about
  wasmtime run --dir . (Join-Path $W 'platodb-conformance.wasm') `
    --libm libm-wasm.txt
  Pop-Location
  $a = [IO.File]::ReadAllBytes((Join-Path $Work 'native.txt'))
  $b = [IO.File]::ReadAllBytes((Join-Path $Work 'wasm.txt'))
  if ([Linq.Enumerable]::SequenceEqual($a, $b)) {
    Write-Output "transcript: native and wasm identical, $($a.Length) bytes"
  } else { Write-Output 'transcript: native and wasm differ'; exit 1 }
  Write-Output 'libm, native and wasm:'
  & $Conf --libm-diff (Join-Path $Work 'libm-native.txt') `
    (Join-Path $Work 'libm-wasm.txt')
} else {
  Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}

Write-Output "== the host: the system's clock and randomness, twice"
Set-Location $Work
Copy-Item (Join-Path $Here 'mint.pasm') .
& $P init host.db | Out-Null
& $P run host.db mint.pasm
& $P run host.db mint.pasm
Write-Output '== a fixed host: PLATODB_NOW=ts:1796169600000000 PLATODB_SEED=10'
$env:PLATODB_NOW = 'ts:1796169600000000'
$env:PLATODB_SEED = '10'
& $P run host.db mint.pasm
Remove-Item Env:PLATODB_NOW
Remove-Item Env:PLATODB_SEED
