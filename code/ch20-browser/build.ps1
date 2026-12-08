# Build the platodb workspace and run its tests (chapter 20), then build
# the two WebAssembly modules the browser pages load into web\pkg\, in
# PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build --locked
Check
cargo test --locked
Check
$Pkg = Join-Path $PSScriptRoot 'web\pkg'
New-Item -ItemType Directory -Force $Pkg | Out-Null
foreach ($f in @('', 'suite')) {
  if ($f) {
    cargo build --locked --target wasm32-unknown-unknown --profile web `
      -p platodb-web --features $f
  } else {
    cargo build --locked --target wasm32-unknown-unknown --profile web `
      -p platodb-web
  }
  Check
  $Name = if ($f) { "platodb-$f.wasm" } else { 'platodb.wasm' }
  Copy-Item 'target\wasm32-unknown-unknown\web\platodb_web.wasm' `
    (Join-Path $Pkg $Name)
}
Get-ChildItem $Pkg -Filter *.wasm | ForEach-Object { "{0,9} {1}" -f $_.Length, $_.Name }
