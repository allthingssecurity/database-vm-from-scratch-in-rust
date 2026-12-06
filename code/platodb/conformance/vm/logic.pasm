; Three-valued logic (spec 11.2): NULL is "unknown". The nine pairs of
; true, false and NULL through and, or and is_distinct; then not.
.program truth_table
.reg r0 bool            ; a
.reg r1 bool            ; b
.reg r2 bool            ; a and b
.reg r3 bool            ; a or b
.reg r4 bool            ; a is distinct from b
        load r0, true
        load r1, true
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, true
        load r1, false
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, true
        load r1, NULL
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, false
        load r1, true
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, false
        load r1, false
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, false
        load r1, NULL
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, NULL
        load r1, true
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, NULL
        load r1, false
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4
        load r0, NULL
        load r1, NULL
        and r2, r0, r1
        or r3, r0, r1
        is_distinct r4, r0, r1
        emit r0..r4

.program not
.reg r0 bool
.reg r1 bool
.reg r2 bool
.reg r3 bool
        load r0, true
        not r1, r0
        load r0, false
        not r2, r0
        load r0, NULL
        not r3, r0              ; not unknown is unknown
        emit r1..r3

.program where_null
; A filter keeps a row only when its test is true: NULL = NULL is NULL,
; not true, so the row is skipped; is_distinct gives a real answer.
.reg r0 int             ; stays NULL
.reg r1 bool
.reg r2 text
        eq r1, r0, r0
        jump_if_not r1, skip
        load r2, 'NULL = NULL kept'
        emit r2..r2
skip:   is_distinct r1, r0, r0
        emit r1..r1

.program not_a_bool
.reg r0 int
.reg r1 bool
        load r0, 1
        and r1, r0, r0
