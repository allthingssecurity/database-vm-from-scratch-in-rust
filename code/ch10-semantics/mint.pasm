; A new session's id and expiry time, from the clock and a random
; number. Both come from the host (spec 13.2): the same answers from
; the host give the same row on every build.
.program mint
.reg r0 int             ; a random 64-bit number: the id
.reg r1 timestamp       ; now
.reg r2 int             ; now, as microseconds
.reg r3 int             ; 30 days in microseconds
.reg r4 timestamp       ; expires
        random r0
        now r1
        cast r2, r1
        load r3, 2592000000000
        add r2, r2, r3
        cast r4, r2
        emit r0..r1
        emit r4..r4
