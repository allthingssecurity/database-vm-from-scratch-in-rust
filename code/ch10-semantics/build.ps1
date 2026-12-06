# Build the platodb workspace and run its tests (chapter 10), in PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
cargo build --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
