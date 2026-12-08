#!/bin/sh
# Chapter 24: sqllogictest at scale. Fetches SQLite's sqllogictest files
# (the mirror chapter 14 uses, at the same commit: 1.1 GB, 622 files)
# into SLT (default: slt/ here, not committed) and runs every file under
# the folders named in PARTS (default "index select random evidence")
# through platodb-conformance --slt, each file on a new database in
# memory. Prints one line per part and the reasons for failing records,
# summed: a SQLSTATE (0A000: not supported) or "wrong" (another answer).
# The per-file lines go to WORK/slt-PART.txt (default WORK: work/ here).
# JOBS files run at a time (default 4). Where `timeout` exists, a file
# gets at most LIMIT seconds (default 900); one that takes longer is
# counted, not waited for.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
SLT=${SLT:-$HERE/slt}
WORK=${WORK:-$HERE/work}
PARTS=${PARTS:-"index select random evidence"}
COMMIT=c93ac416f05635ff5cc490009add936d9753d01d
mkdir -p "$WORK"
if [ ! -d "$SLT/test" ]; then
  git init -q "$SLT"
  git -C "$SLT" fetch -q --depth 1 \
    https://github.com/gregrahn/sqllogictest "$COMMIT"
  git -C "$SLT" checkout -q FETCH_HEAD
fi
cd "$HERE/../platodb"
cargo build -q --locked --release -p platodb-conformance
T="$PWD/target/release/platodb-conformance"
LIMIT=${LIMIT:-900}
JOBS=${JOBS:-4}
STOP=
command -v timeout >/dev/null 2>&1 && STOP="timeout $LIMIT"
export T STOP SLT
for part in $PARTS; do
  out="$WORK/slt-$part.txt"
  : > "$out"
  # select1.test ... select5.test sit at the top of test/.
  case $part in
    select) files=$(ls "$SLT"/test/select*.test) ;;
    *) files=$(find "$SLT/test/$part" -name '*.test' | sort) ;;
  esac
  rm -rf "$WORK/slt-$part"
  mkdir -p "$WORK/slt-$part"
  # One output per file, JOBS at a time, then joined in file order.
  i=0
  for f in $files; do
    i=$((i + 1))
    printf '%05d %s\n' "$i" "$f"
  done | xargs -P "$JOBS" -L 1 sh -c '
    o="$0/$1.txt"
    echo "== ${2#"$SLT"/test/}" > "$o"
    $STOP "$T" --slt "$2" >> "$o" 2>&1 || echo "  run failed" >> "$o"
  ' "$WORK/slt-$part"
  cat "$WORK/slt-$part"/*.txt > "$out"
  rm -rf "$WORK/slt-$part"
  awk -v part="$part" '
    /^== / { files++ }
    /: statements / {
      split($3, s, "/"); split($6, q, "/")
      so += s[1]; st += s[2]; qo += q[1]; qt += q[2]; sk += $9
    }
    /^ +[0-9]+ / {
      w = $0; sub(/^ +[0-9]+ +/, "", w); sub(/ +first:.*/, "", w)
      why[w] += $1
    }
    /run failed/ { broke++ }
    END {
      printf "%s: %d files, statements %d/%d ok, queries %d/%d ok, %d skipped, %d files that failed or ran out of time\n",
        part, files, so, st, qo, qt, sk, broke
      for (w in why) printf "  %9d %s\n", why[w], w
    }' "$out"
done
