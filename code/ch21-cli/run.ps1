# Chapter 21 in PowerShell: one database file, four doors (run.sh says
# what each step shows). On Windows the C library is platodb.lib (static)
# and platodb.dll (shared); the C programs are built with the MSVC
# compiler (cl, from a Developer PowerShell) against platodb.lib and the
# system libraries Rust names for the target. PYTHON names the Python 3
# (python); BROWSERS the browsers ("none" skips them); WORK the folder
# for the files (work\ here).
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli
Check
cargo build -q --locked --release -p platodb --example social
Check
cargo rustc -q --locked --release -p platodb --features capi --lib `
  --crate-type cdylib,staticlib
Check
$T = Join-Path $C 'target\release'
$P = Join-Path $T 'platodb.exe'
$Python = if ($env:PYTHON) { $env:PYTHON } else { 'python' }
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
$env:WORK = $Work
Remove-Item -Recurse -Force $Work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force (Join-Path $Work 'bin') | Out-Null
$Sys = 'ws2_32.lib userenv.lib ntdll.lib bcrypt.lib advapi32.lib kernel32.lib'
foreach ($p in @('query', 'post')) {
  cl /nologo /O2 /I (Join-Path $C 'platodb\include') (Join-Path $Here "c\$p.c") `
    (Join-Path $T 'platodb.lib') $Sys.Split(' ') `
    /Fe:(Join-Path $Work "bin\$p.exe") /Fo:(Join-Path $Work 'bin\') | Out-Null
  Check
}
$env:PLATODB_LIB = Join-Path $T 'platodb.dll'
$Q = Join-Path $Work 'bin\query.exe'
$Py = Join-Path $Here 'python'
$Questions = Join-Path $Here 'questions.sql'
$Later = Join-Path $Here 'later.sql'
Set-Location $Work
function Same($a, $b) {
  (Get-FileHash $a).Hash -eq (Get-FileHash $b).Hash
}

'== the library'
Get-ChildItem $T -Filter 'platodb.*' |
  Where-Object { $_.Extension -in '.lib', '.dll' } |
  ForEach-Object { "$($_.Length) $($_.Name)" }
$Abi = 'import sys; sys.path.insert(0, sys.argv[1]); import platodb; ' +
  'print(platodb._lib.pdb_abi_version(), platodb.version)'
$v = & $Python -c $Abi $Py
"C ABI version $v"

'== social.db, and four doors on one copy'
& (Join-Path $T 'examples\social.exe') social.db 10000 2>&1 | Select-Object -Last 1
Copy-Item social.db shared.db
Get-Content $Questions | & $P shell --mode list shared.db > shell.txt
Get-Content $Questions | & $Q shared.db > c.txt
Get-Content $Questions | & $Python (Join-Path $Py 'query.py') shared.db > python.txt
Get-Content shell.txt
if ((Same shell.txt c.txt) -and (Same shell.txt python.txt)) {
  "C and Python: the shell's answers, byte for byte"
}

'== a post from C, a sign-up from Python'
& (Join-Path $Work 'bin\post.exe') shared.db 900002 'hello from C'
& $Python (Join-Path $Py 'signup.py') shared.db
Get-Content $Later | & $P shell --mode list shared.db > later-shell.txt
Get-Content $Later | & $Q shared.db > later-c.txt
Get-Content $Later | & $Python (Join-Path $Py 'query.py') shared.db > later-python.txt
Get-Content later-shell.txt
if ((Same later-shell.txt later-c.txt) -and (Same later-shell.txt later-python.txt)) {
  "C and Python: the shell's answers, byte for byte"
}

'== the browser'
& $P export shared.db to-browser.db
Get-Content $Questions | & $P sql to-browser.db > questions-rows.txt 2>&1
Get-Content $Later | & $P sql to-browser.db > later-rows.txt 2>&1
$Browsers = if ($env:BROWSERS) { $env:BROWSERS } else { 'chromium firefox webkit' }
if ($Browsers -ne 'none') {
  Set-Location $C
  cargo build -q --locked --target wasm32-unknown-unknown --profile web -p platodb-web
  Check
  $Pkg = Join-Path $Here '..\ch20-browser\web\pkg'
  New-Item -ItemType Directory -Force $Pkg | Out-Null
  Copy-Item 'target\wasm32-unknown-unknown\web\platodb_web.wasm' (Join-Path $Pkg 'platodb.wasm')
  Set-Location (Join-Path $Here '..\ch20-browser')
  if (-not (Test-Path node_modules)) { npm ci --no-audit --no-fund }
  Set-Location $Here
  $env:BROWSERS = $Browsers
  node test\browser.mjs
  Check
  Set-Location $Work
  foreach ($b in $Browsers.Split(' ')) {
    if ((Same questions-rows.txt "$b\questions.txt") -and (Same later-rows.txt "$b\later.txt")) {
      "${b}: platodb sql's answers, byte for byte"
    }
    & $P check "$b\from-browser.db" | Select-Object -Last 1
    Get-Content $Later | & $P shell --mode list "$b\from-browser.db" > "$b\later-shell.txt"
    Get-Content $Later | & $Q "$b\from-browser.db" > "$b\later-c.txt"
    Get-Content $Later |
      & $Python (Join-Path $Py 'query.py') "$b\from-browser.db" > "$b\later-python.txt"
    if ((Same "$b\later-shell.txt" "$b\later-c.txt") -and
        (Same "$b\later-shell.txt" "$b\later-python.txt")) {
      "${b}: its file asked by the shell, C and Python: the same answers"
    }
  }
  Get-Content "$($Browsers.Split(' ')[0])\later-shell.txt" | Select-Object -First 1
  Copy-Item to-browser.db moved.db
  & $P sql moved.db "UPDATE users SET city = 'Porto' WHERE id = 100002"
  Get-ChildItem moved.db, */from-browser.db | ForEach-Object {
    "$((Get-FileHash $_).Hash.ToLower())  $(Resolve-Path -Relative $_)"
  }
}

'== format versions: a file from a future platodb'
Copy-Item social.db future.db
Copy-Item social.db readonly.db
& $P debug version future.db 2 2
& $P debug version readonly.db 1 2
'SELECT count(*) FROM users;' | Set-Content count.sql
"UPDATE users SET city = 'Oslo' WHERE id = 1;" | Set-Content move.sql
Get-Content count.sql | & $P shell future.db 2>&1
Get-Content count.sql | & $Q future.db 2>&1
Get-Content count.sql | & $Python (Join-Path $Py 'query.py') future.db 2>&1
& $P import fresh.db future.db 2>&1
if (-not (Test-Path fresh.db)) { 'fresh.db: not made' }
Get-Content count.sql | & $P shell --mode list readonly.db
Get-Content move.sql | & $P shell readonly.db 2>&1
Get-Content move.sql | & $Q readonly.db 2>&1

'== .dump, and the dump read back'
'.dump' | & $P shell shared.db > dump.sql
Get-Content dump.sql | & $P shell restored.db > restore.txt
'.dump' | & $P shell restored.db > dump2.sql
"$((Get-Content dump.sql).Count) lines in dump.sql"
Get-Content dump.sql | Where-Object { $_ -notmatch '^(INSERT|\.kv batch)' }
Get-Content restore.txt | Select-Object -Last 3
if (Same dump.sql dump2.sql) { 'the restored file dumps the same script' }
Get-Content $Questions | & $P sql restored.db > restored-rows.txt 2>&1
Get-Content $Questions | & $P sql shared.db > shared-rows.txt 2>&1
if (Same shared-rows.txt restored-rows.txt) { 'and gives the same answers' }
if (-not (Same shared.db restored.db)) {
  "different bytes: shared.db $((Get-Item shared.db).Length), " +
    "restored.db $((Get-Item restored.db).Length)"
}
& $P check restored.db | Select-Object -Last 1
