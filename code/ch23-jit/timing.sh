#!/bin/sh
# Chapter 23's timings, for the Linux lab VM only (n2-standard-2 with a
# Local SSD, as chapter 22's): the numbers mean something only on the
# machine the chapter names. Run run.sh first with WORK on the SSD; this
# script uses its files (lineitem.db with its column copy, q1.pasm).
#
# Each timed command is one process, timed by hyperfine (-N, 3 warm-ups,
# 20 runs; output to /dev/null); the JSON goes to WORK/timing-*.json and
# a median line per command to standard output. Q1 and Q6 on the rows
# (PLATODB_COLUMNS=off) and on the column copy, four ways each:
# chapter 19's plan interpreted (PLATODB_DISABLE=hashagg, PLATODB_JIT=off),
# chapter 23's plan interpreted, compiled before the first instruction
# (always, which includes compiling), and the default (compiled after
# 40,000 instructions). Then sum.pasm interpreted and compiled, and
# `cost --time` for sum.pasm and q1.pasm: compile and instance times,
# nanoseconds an instruction both ways, and the break-even point.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-cli --features jit
cargo build -q --locked --release -p platodb-jit --example cost
T="$PWD/target/release"
P="$T/platodb"
WORK=${WORK:-$HERE/work}
cd "$WORK"
uname -sr
nproc
hyperfine --version
"$P" --version
df -h . | tail -1
Q1=$(grep -v '^--' "$HERE/../ch19-columns/tpch.sql" | sed -n 1p)
Q6=$(grep -v '^--' "$HERE/../ch19-columns/tpch.sql" | sed -n 2p)

# name, then the environment and the command, as hyperfine runs it.
# hyperfine -N splits the command into words as a shell would, so the
# query goes in double quotes: one argument, its own quotes kept.
time_it() {
  name=$1
  shift
  hyperfine -N -w 3 -r 20 --output null --export-json "timing-$name.json" \
    "env $*" > /dev/null
  python3 - "timing-$name.json" "$name" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))["results"][0]
t = sorted(x * 1000 for x in r["times"])
print(f"{sys.argv[2]}: median {r['median'] * 1000:.3f} ms "
      f"({t[0]:.3f} to {t[-1]:.3f}), {len(t)} runs")
PY
}

for layout in rows copy; do
  cols=on
  [ $layout = rows ] && cols=off
  for q in 1 6; do
    eval "text=\$Q$q"
    time_it "q$q-$layout-ch19" PLATODB_COLUMNS=$cols \
      PLATODB_DISABLE=hashagg PLATODB_JIT=off "$P" sql lineitem.db "\"$text\""
    time_it "q$q-$layout-interpreted" PLATODB_COLUMNS=$cols \
      PLATODB_JIT=off "$P" sql lineitem.db "\"$text\""
    time_it "q$q-$layout-always" PLATODB_COLUMNS=$cols \
      PLATODB_JIT=always "$P" sql lineitem.db "\"$text\""
    time_it "q$q-$layout-default" PLATODB_COLUMNS=$cols \
      "$P" sql lineitem.db "\"$text\""
  done
done
time_it sum-interpreted PLATODB_JIT=off "$P" run sum.db sum.pasm
time_it sum-compiled PLATODB_JIT=always "$P" run sum.db sum.pasm
"$T/examples/cost" --time sum.pasm q1.pasm
