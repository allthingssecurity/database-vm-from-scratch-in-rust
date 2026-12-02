#!/usr/bin/env python3
"""Summarise one fio JSON result: IOPS, MB/s, completion latency, fsyncs."""
import json, sys
j = json.load(sys.stdin)["jobs"][0]
n, L = sys.argv[1], sys.argv[2]
for k in ("read", "write"):
    r = j[k]
    if r["io_bytes"] == 0:
        continue
    p = r["clat_ns"].get("percentile", {})
    p50, p99 = p.get("50.000000", 0) / 1000, p.get("99.000000", 0) / 1000
    print(f"{L:5} {n:27} {k:5} {r['iops']:8.0f} IOPS {r['bw'] * 1.024 / 1000:7.1f} MB/s"
          f"  clat p50 {p50:6.0f} us p99 {p99:6.0f} us")
s = j.get("sync", {})
if s.get("lat_ns", {}).get("N"):
    lat = s["lat_ns"]; p = lat.get("percentile", {})
    p50, p99 = p.get("50.000000", 0) / 1000, p.get("99.000000", 0) / 1000
    rate = lat["N"] / (j["job_runtime"] / 1000)
    print(f"{L:5} {n:27} fsync {rate:8.0f} /s   fdatasync lat p50 {p50:6.0f} us"
          f" p99 {p99:6.0f} us mean {lat['mean'] / 1000:.0f} us")
