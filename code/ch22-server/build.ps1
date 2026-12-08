# Build the platodb workspace and run its tests (chapter 22: with the
# server crate, platodb-server, and `platodb serve`), in PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build --locked
Check
cargo test --locked
Check
cargo build --locked --release -p platodb-cli
Check
& target\release\platodb.exe --help | Select-String -Context 0,2 'platodb serve'
