; Comparisons give true, false or NULL; NULL in gives NULL out, and a
; jump on "not true" treats NULL as not true (spec 8.2.1, 8.2.3).
.program compare
.reg r0 int
.reg r1 int
.reg r2 int             ; stays NULL
.reg r3 bool
.reg r4 bool
.reg r5 bool
.reg r6 bool
.reg r7 bool
.reg r8 bool
        load r0, 1
        load r1, 2
        lt r3, r0, r1
        ge r4, r0, r1
        eq r5, r0, r0
        ne r6, r0, r1
        eq r7, r0, r2
        eq r8, r2, r2
        emit r3..r8
        jump_if_not r7, skip
        emit r0..r0
skip:   jump_if_null r7, null
        emit r1..r1
null:   halt

.program types_in_order
; Values of different types compare in the key order of spec 3.2.1.
.reg r0 int
.reg r1 text
.reg r2 bool
        load r0, 99
        load r1, 'a'
        lt r2, r0, r1
        emit r2..r2
