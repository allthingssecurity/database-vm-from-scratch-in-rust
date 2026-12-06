; Integer add and sub; overflow is an error, never a wrapped number
; (spec 8.2.4).
.program arith
.reg r0 int
.reg r1 int
.reg r2 int
.reg r3 int
        load r0, 40
        load r1, 2
        add r2, r0, r1
        sub r3, r1, r0
        emit r2..r3
        add r2, r0, r3          ; 40 + -38
        emit r2..r2

.program null_in_null_out
.reg r0 int
.reg r1 int
        load r0, 1
        add r1, r0, r1
        emit r1..r1

.program overflow
.reg r0 int
.reg r1 int
        load r0, 9223372036854775807
        load r1, 1
        add r0, r0, r1
        emit r0..r0

.program not_ints
.reg r0 int
.reg r1 text
.reg r2 int
        load r0, 1
        load r1, 'one'
        add r2, r0, r1
