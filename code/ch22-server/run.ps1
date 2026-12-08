# Chapter 22 in PowerShell: platodb as a PostgreSQL server (run.sh says
# what each step shows). PSQL and PGBENCH name PostgreSQL 19's psql.exe
# and pgbench.exe (on the PATH by default); PYTHON a Python 3 with
# psycopg 3 (python); PORT the server's port (5433); WORK the folder for
# the files (work\ here). Stop-Process -Force ends the server as SIGKILL
# does on Linux: no code of the server runs after it.
$ErrorActionPreference = 'Continue'
$Here = $PSScriptRoot
Set-Location (Join-Path $Here '..\platodb')
$C = (Get-Location).Path
function Check { if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
cargo build -q --locked --release -p platodb-cli
Check
cargo build -q --locked --release -p platodb --example social
Check
$T = Join-Path $C 'target\release'
$P = Join-Path $T 'platodb.exe'
$Psql = if ($env:PSQL) { $env:PSQL } else { 'psql' }
$Pgbench = if ($env:PGBENCH) { $env:PGBENCH } else { 'pgbench' }
$Python = if ($env:PYTHON) { $env:PYTHON } else { 'python' }
$Port = if ($env:PORT) { $env:PORT } else { '5433' }
$Work = if ($env:WORK) { $env:WORK } else { Join-Path $Here 'work' }
Remove-Item -Recurse -Force $Work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Work | Out-Null
Set-Location $Work
$env:PGHOST = '127.0.0.1'; $env:PGPORT = $Port
$env:PGUSER = 'reader'; $env:PGDATABASE = 'social'
$Dsn = "host=127.0.0.1 port=$Port user=reader dbname=social"
$Questions = Join-Path $Here 'questions.sql'
$script:Server = $null
function Start-Server {
  $script:Server = Start-Process -FilePath $P -PassThru -NoNewWindow `
    -ArgumentList 'serve', 'social.db', '--listen', "127.0.0.1:$Port" `
    -RedirectStandardOutput serve.out -RedirectStandardError serve.err
  for ($i = 0; $i -lt 100; $i++) {
    & $Psql -X -q -c '' 2>$null
    if ($LASTEXITCODE -eq 0) { return }
    Start-Sleep -Milliseconds 100
  }
  'the server did not start'; Get-Content serve.err; exit 1
}
function Stop-Server {
  Stop-Process -Id $script:Server.Id -Force
  $script:Server.WaitForExit()
}
function Sums {
  $q = @('SELECT count(*), sum(abalance) FROM pgbench_accounts',
         'SELECT count(*), sum(tbalance) FROM pgbench_tellers',
         'SELECT count(*), sum(bbalance) FROM pgbench_branches',
         'SELECT count(*), sum(delta) FROM pgbench_history')
  $q | ForEach-Object { & $Psql -X -A -t -F ' ' -c $_ }
}
function Same {
  $q = @('SELECT sum(abalance) FROM pgbench_accounts',
         'SELECT sum(tbalance) FROM pgbench_tellers',
         'SELECT sum(bbalance) FROM pgbench_branches',
         'SELECT sum(delta) FROM pgbench_history')
  ($q | ForEach-Object { & $Psql -X -A -t -c $_ } | Sort-Object -Unique).Count
}
function Count-History {
  (& $P sql social.db 'SELECT count(*) FROM pgbench_history' |
    Select-Object -Index 1).Trim('()')
}
& $Psql --version
& $Pgbench --version
& $Python -c 'import psycopg; print("psycopg", psycopg.__version__)'

'== social.db, served'
& (Join-Path $T 'examples\social.exe') social.db 10000 2>&1 | Select-Object -Last 1
$env:PLATODB_TRACE = 'wire'
Start-Server
Remove-Item Env:PLATODB_TRACE
Get-Content serve.out -TotalCount 1

'== questions.sql: psql through the server, the shell on the file'
& $Psql -X -A -t -f $Questions | Set-Content psql.txt
Get-Content $Questions | & $P shell --mode list social.db | Set-Content shell.txt
Get-Content psql.txt
if ((Get-FileHash psql.txt).Hash -eq (Get-FileHash shell.txt).Hash) {
  'psql and the shell: the same bytes'
} else { 'psql and the shell differ'; exit 1 }

"== psql's \dt and \d users"
& $Psql -X -c '\dt' -c '\d users'

'== a driver: psycopg, a prepared statement'
& $Python (Join-Path $Here 'python\prepared.py') $Dsn
Check
'== two sessions'
& $Python (Join-Path $Here 'python\isolation.py') $Dsn
Check
Stop-Server

'== pgbench -i -I dtGp'
Start-Server
& $Pgbench -i -I dtGp 2>&1 | Where-Object { "$_" -notmatch '^done in' }
Sums
foreach ($mode in 'simple', 'extended', 'prepared') {
  "== pgbench -n -M $mode -c 4 -t 250"
  & $Pgbench -n -M $mode -c 4 -t 250 2>&1 | Set-Content "bench-$mode.txt"
  Get-Content "bench-$mode.txt" |
    Select-String '^(query mode|number of clients|number of transactions|number of failed)'
  Sums
  "distinct sums of balances and deltas: $(Same)"
}
Stop-Server
& $P check social.db | Select-Object -Last 1

'== the crash test: Stop-Process -Force while pgbench runs'
$before = [int](Count-History)
$logged = 0
foreach ($round in 1..3) {
  Start-Server
  Remove-Item pgbench_log.* -ErrorAction SilentlyContinue
  $bench = Start-Process -FilePath $Pgbench -PassThru -NoNewWindow `
    -ArgumentList '-n', '-c', '4', '-T', '60', '-l' `
    -RedirectStandardOutput "crash-$round.txt" -RedirectStandardError "crash-$round.err"
  Start-Sleep -Seconds 2
  Stop-Server
  $bench.WaitForExit()
  $done = (Get-Content pgbench_log.* | Measure-Object -Line).Lines
  $logged += $done
  "round ${round}: server killed; pgbench logged $done transactions as done"
}
& $P check social.db | Select-Object -Last 1
$after = [int](Count-History)
"history rows: $before before, $after after: $($after - $before) new; pgbench logged $logged as done"
if ($after - $before -ge $logged) {
  'every transaction pgbench was told had committed is in the file'
} else { 'a logged transaction is missing'; exit 1 }
Start-Server
Sums
"distinct sums of balances and deltas: $(Same)"
Stop-Server
'== the same file in the shell'
@'
SELECT count(*) FROM pgbench_history;
SELECT tid, bid, aid, delta FROM pgbench_history ORDER BY rowid DESC LIMIT 1;
SELECT id, name, city FROM users WHERE id = 4242;
'@ | & $P shell --mode list social.db
