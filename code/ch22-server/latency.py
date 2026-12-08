"""Chapter 22: latency percentiles from pgbench's per-transaction logs
(`pgbench -l`), for the timing runs on Linux. Each log line is `client
transaction latency script_no epoch_s epoch_us` (latency in
microseconds; pgbench's documentation, "Per-Transaction Logging").
Usage: latency.py pgbench_log.*
"""
import sys

lat = []
for name in sys.argv[1:]:
    with open(name) as f:
        for line in f:
            parts = line.split()
            if len(parts) >= 3 and parts[2].isdigit():
                lat.append(int(parts[2]))
if not lat:
    sys.exit("no transactions in the logs")
lat.sort()


def pct(p):
    # nearest-rank percentile
    k = max(1, -(-len(lat) * p // 100))
    return lat[int(k) - 1]


print(f"{len(lat)} transactions; latency in ms: p50 {pct(50) / 1000:.3f}, "
      f"p95 {pct(95) / 1000:.3f}, p99 {pct(99) / 1000:.3f}, max {lat[-1] / 1000:.3f}")
