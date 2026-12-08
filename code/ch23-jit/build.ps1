# Build the platodb workspace and run its tests (chapter 23: with the JIT
# crate, platodb-jit), then the command line and the suite with the JIT,
# in PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build --locked
Check
cargo test --locked
Check
cargo build --locked --release -p platodb-cli -p platodb-conformance --features jit
Check
& target\release\platodb.exe --version
