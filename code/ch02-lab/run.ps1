# Chapter 2 in PowerShell: show the toolchain, then run platodb natively
# and, when wasmtime is installed, as a wasm32-wasip2 program.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
Write-Output '== toolchain'
rustc --version
cargo --version
rustup target list --installed
Write-Output '== platodb --version'
cargo run -q --locked -p platodb-cli -- --version
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Output '== platodb --help'
cargo run -q --locked -p platodb-cli -- --help
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Output '== an argument platodb does not know'
cargo run -q --locked -p platodb-cli -- --frobnicate
if ($LASTEXITCODE -ne 0) { Write-Output "exit status $LASTEXITCODE" }
Write-Output '== platodb --version, built for wasm32-wasip2, run by wasmtime'
if (Get-Command wasmtime -ErrorAction SilentlyContinue) {
    cargo build -q --locked -p platodb-cli --target wasm32-wasip2
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    wasmtime --version
    wasmtime run target\wasm32-wasip2\debug\platodb.wasm --version
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} else {
    Write-Output 'wasmtime is not installed: skipped (chapter 2, section 2.3)'
}
exit 0
