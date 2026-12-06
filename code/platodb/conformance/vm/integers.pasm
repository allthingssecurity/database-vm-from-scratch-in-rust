; 64-bit integers (spec 11.5): exact results or an error, never a
; wrapped number. Division truncates toward zero; a remainder has the
; sign of the dividend.
.program mul_div_rem
.reg r0 int             ; 7
.reg r1 int             ; -7
.reg r2 int             ; 2
.reg r3 int             ; 3
.reg r4 int             ; -3
.reg r5 int
.reg r6 int
.reg r7 int
.reg r8 int
.reg r9 int
.reg r10 int
        load r0, 7
        load r1, -7
        load r2, 2
        load r3, 3
        load r4, -3
        mul r5, r0, r2          ; 14
        div r6, r0, r2          ; 3
        div r7, r1, r2          ; -3, not -4
        rem r8, r1, r3          ; -1
        rem r9, r0, r4          ; 1
        neg r10, r0             ; -7
        emit r5..r10

.program mul_overflow
.reg r0 int
.reg r1 int
        load r0, 4611686018427387904    ; 2^62
        load r1, 2
        mul r0, r0, r1

.program div_by_zero
.reg r0 int
.reg r1 int
        load r0, 1
        load r1, 0
        div r0, r0, r1

.program rem_by_zero
.reg r0 int
.reg r1 int
        load r0, 1
        load r1, 0
        rem r0, r0, r1

.program min_div_minus_one
; -2^63 / -1 is 2^63, one more than the largest int.
.reg r0 int
.reg r1 int
        load r0, -9223372036854775808
        load r1, -1
        div r0, r0, r1

.program min_rem_minus_one
; The remainder is 0, although the division overflows.
.reg r0 int
.reg r1 int
        load r0, -9223372036854775808
        load r1, -1
        rem r0, r0, r1
        emit r0..r0

.program neg_min
.reg r0 int
        load r0, -9223372036854775808
        neg r0, r0
