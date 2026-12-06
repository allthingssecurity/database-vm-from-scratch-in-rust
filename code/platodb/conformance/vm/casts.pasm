; cast (spec 11.6): the value converted to the type of the register it
; goes to, by rules that round one defined way.
.program int_to_float
; 2^53 + 1 has no double; the nearest, ties to even, is 2^53.
.reg r0 int
.reg r1 float
        load r0, 9007199254740993
        cast r1, r0
        emit r1..r1

.program float_to_int
; Nearest integer, ties to even, as PostgreSQL's rint().
.reg r0 float
.reg r1 int
.reg r2 int
.reg r3 int
.reg r4 int
.reg r5 int
        load r0, 3.5
        cast r1, r0
        load r0, 2.5
        cast r2, r0
        load r0, -2.5
        cast r3, r0
        load r0, 2.4999
        cast r4, r0
        load r0, -0.0
        cast r5, r0
        emit r1..r5

.program nan_to_int
.reg r0 float
.reg r1 int
        load r0, nan
        cast r1, r0

.program too_big_for_int
.reg r0 float
.reg r1 int
        load r0, 1e19
        cast r1, r0

.program to_text
; Floats as text: the fewest digits that read back as the same double.
.reg r0 float
.reg r1 float
.reg r2 int
.reg r3 bool
.reg r4 text
.reg r5 text
.reg r6 text
.reg r7 text
.reg r8 text
.reg r9 text
.reg r10 text
.reg r11 text
        load r0, 0.1
        load r1, 0.2
        add r0, r0, r1
        cast r4, r0             ; 0.1 + 0.2
        load r0, 1.0
        load r1, 3.0
        div r0, r0, r1
        cast r5, r0             ; 1 / 3
        load r0, 1e300
        cast r6, r0
        load r0, 100.0
        cast r7, r0
        load r0, -0.0
        cast r8, r0
        load r0, nan
        cast r9, r0
        load r2, -42
        cast r10, r2
        load r3, true
        cast r11, r3
        emit r4..r11

.program timestamps
.reg r0 int
.reg r1 timestamp
.reg r2 int
        load r0, 1796169600000000
        cast r1, r0
        cast r2, r1
        emit r1..r2

.program no_such_cast
.reg r0 bool
.reg r1 int
        load r0, true
        cast r1, r0
