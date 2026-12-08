# Build the platodb workspace and run its tests (chapter 24: with the
# property tests and the replay of fuzz/regress/), then the release
# builds run.ps1 uses, in PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build --locked
Check
cargo test --locked
Check
cargo build --locked --release -p platodb-cli -p platodb-conformance --features jit
Check
cargo build --locked --release -p platodb-conformance --example versus --example seeds
Check
& target\release\platodb.exe --version
