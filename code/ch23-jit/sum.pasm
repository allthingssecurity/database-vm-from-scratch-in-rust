; Chapter 23: the sum of the squares of 1 to 1,000,000, by a counted
; loop (spec 8.2.1): four instructions a pass, all of them ones the JIT
; compiles. The interpreter runs about 4,000,000 instructions; compiled
; code runs the same 4,000,000, as one block entered once.
.program sum
.reg r0 int             ; passes left
.reg r1 int             ; i
.reg r2 int             ; the sum
.reg r3 int             ; 1
.reg r4 int             ; i * i
.result sum int
        load r0, 999999
        load r1, 0
        load r2, 0
        load r3, 1
again:  add r1, r1, r3
        mul r4, r1, r1
        add r2, r2, r4
        loop r0, again
        emit r2..r2
