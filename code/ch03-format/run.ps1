# Chapter 3 in PowerShell: a new database file and its header; keys and
# rows byte by byte; a flipped bit caught by the header checksum; the
# key-order property tests with a million cases; the wasm build's file.
$ErrorActionPreference = 'Stop'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
cargo build -q --locked -p platodb-cli
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$P = Join-Path (Get-Location) 'target\debug\platodb.exe'
$Work = Join-Path $Here 'work'
if (Test-Path $Work) { Remove-Item -Recurse -Force $Work }
New-Item -ItemType Directory $Work | Out-Null
Set-Location $Work
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
Write-Output '== platodb init new.db'
& $P init new.db; Check
Write-Output '== platodb inspect new.db'
& $P inspect new.db; Check
Write-Output '== the first 64 bytes'
& $P debug dump new.db 0 64; Check
Write-Output '== a key, part by part'
& $P debug key 42 Pune desc:ts:0 NULL; Check
& $P debug decode 152a3050756e650001cd7fffffffffffffff01; Check
Write-Output '== values sorted by their key bytes'
& $P debug sort 10 -3 2.5 NULL Pune nan -0.0 0.0 inf -inf "x'00'" true ts:5
Check
Write-Output '== a descending column of strings'
& $P debug sort "desc:'a'" "desc:'a\x00'" "desc:'b'" "desc:''"; Check
Write-Output '== BINARY, then NOCASE (folded down, as SQLite does)'
& $P debug sort B a _ Z; Check
& $P debug sort nocase:B nocase:a _ nocase:Z; Check
Write-Output '== a row'
& $P debug row 42 Ada NULL 1.5 -0.0; Check
Write-Output '== CRC32C check value'
& $P debug crc32c 123456789; Check
Write-Output '== one flipped bit in the header'
Copy-Item new.db bad.db
& $P debug flip bad.db 28; Check
& $P inspect bad.db
if ($LASTEXITCODE -ne 0) { Write-Output "exit status $LASTEXITCODE" }
Write-Output '== property tests, a million cases each (release build)'
Set-Location (Join-Path $Here '..\platodb')
$env:PLATODB_CASES = '1000000'
cargo test -q --release --locked -p platodb-format --test keys -- --nocapture --test-threads 1
$status = $LASTEXITCODE
Remove-Item Env:\PLATODB_CASES
if ($status -ne 0) { exit $status }
Write-Output '== the same new.db from the wasm32-wasip2 build'
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
    cargo build -q --locked -p platodb-cli --target wasm32-wasip2; Check
    $Wasm = Join-Path $Here '..\platodb\target\wasm32-wasip2\debug\platodb.wasm'
    Set-Location $Work
    wasmtime run --dir . $Wasm init wasm.db; Check
    $a = (Get-FileHash new.db).Hash
    $b = (Get-FileHash wasm.db).Hash
    if ($a -eq $b) { Write-Output 'new.db and wasm.db are identical' }
    else { Write-Output 'new.db and wasm.db differ'; exit 1 }
} else {
    Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}
exit 0
