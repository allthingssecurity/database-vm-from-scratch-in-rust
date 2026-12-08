# Build the platodb workspace and run its tests (chapter 25: with the
# plugin crate, platodb-plugin), then the command line with plugins and
# the JIT, and the example plugins as WebAssembly modules, in PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build --locked
Check
cargo test --locked
Check
cargo build --locked --release -p platodb-cli -p platodb-conformance --features platodb-cli/plugin,jit
Check
& target\release\platodb.exe --version
Set-Location (Join-Path $PSScriptRoot 'plugins')
cargo build --locked --release --target wasm32-unknown-unknown
Check
