# Build the platodb workspace and run its tests (chapter 2), in PowerShell.
# The first cargo command in code\platodb installs the toolchain that
# rust-toolchain.toml names, if rustup does not have it yet.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
cargo build --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
