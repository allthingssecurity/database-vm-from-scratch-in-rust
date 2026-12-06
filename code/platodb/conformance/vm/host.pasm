; The host (spec 13.2): the clock and random numbers come from outside
; the machine, once per run. The suite's host says 2026-12-02T00:00:00Z
; and seed 10 (spec 14.2), so the output is fixed.
.program clock
.reg r0 timestamp
.reg r1 timestamp
.reg r2 bool
        now r0
        now r1                  ; the same moment for the whole run
        eq r2, r0, r1
        emit r0..r2

.program dice
.reg r0 int
.reg r1 int
.reg r2 int
        random r0
        random r1
        random r2
        emit r0..r2

.program clock_into_int
.reg r0 int
        now r0
