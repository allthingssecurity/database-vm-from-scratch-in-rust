# Build the platodb workspace and run its tests (chapter 21), then the C
# library (platodb.lib, static, and platodb.dll with platodb.dll.lib) with
# the feature `capi`, and check include\platodb.h against cbindgen's
# output when cbindgen is installed, in PowerShell.
Set-Location (Join-Path $PSScriptRoot '..\platodb')
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build --locked
Check
cargo test --locked
Check
cargo test --locked -p platodb --features capi --lib capi
Check
cargo rustc --locked --release -p platodb --features capi --lib `
  --crate-type cdylib,staticlib
Check
Get-ChildItem target\release -Filter 'platodb.*' |
  ForEach-Object { "{0,9} {1}" -f $_.Length, $_.Name }
if (Get-Command cbindgen -ErrorAction SilentlyContinue) {
  Set-Location platodb
  cbindgen --config cbindgen.toml --output target-platodb.h src\capi.rs
  Check
  $a = Get-Content include\platodb.h -Raw
  $b = Get-Content target-platodb.h -Raw
  Remove-Item target-platodb.h
  if ($a -ne $b) { 'include\platodb.h differs from cbindgen''s output'; exit 1 }
  'include\platodb.h: what cbindgen writes'
}
