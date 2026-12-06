; IEEE 754 doubles (spec 11.5): one rounding per operation, in the
; order the program says; NaN canonical, equal to itself and above
; +inf; -0.0 equal to 0.0 but kept in a row; overflow, underflow and
; division by zero are errors, as in PostgreSQL.
.program order_matters
.reg r0 float           ; 0.1
.reg r1 float           ; 0.2
.reg r2 float           ; 0.3
.reg r3 float
.reg r4 float
.reg r5 float
.reg r6 bool
        load r0, 0.1
        load r1, 0.2
        load r2, 0.3
        add r3, r0, r1          ; 0.1 + 0.2
        add r4, r3, r2          ; (0.1 + 0.2) + 0.3
        add r5, r1, r2
        add r5, r0, r5          ; 0.1 + (0.2 + 0.3)
        eq r6, r4, r5
        emit r3..r6

.program special_values
.reg r0 float           ; inf
.reg r1 float           ; 0.0
.reg r2 float
.reg r3 float
.reg r4 float
.reg r5 float
.reg r6 bool
.reg r7 bool
.reg r8 bool
        load r0, inf
        load r1, 0.0
        sub r2, r0, r0          ; inf - inf: NaN
        mul r3, r1, r0          ; 0 * inf: NaN
        add r4, r0, r0          ; inf in, inf out: no error
        neg r5, r1              ; -0.0
        eq r6, r2, r3           ; NaN = NaN
        gt r7, r2, r0           ; NaN > inf
        eq r8, r5, r1           ; -0.0 = 0.0
        emit r2..r8

.program stored
; What reaches the file: the row keeps -0.0, the key does not, and the
; NaN is the canonical one whatever the CPU made (its bytes end f8 7f).
.reg r0 float           ; inf
.reg r1 float           ; NaN
.reg r2 float           ; -0.0
.reg r3 bytes
.reg r4 bytes
.reg r5 float
.reg r6 float
.reg r7 float
.cursor c0 kv write
        begin write
        open c0
        load r0, inf
        sub r1, r0, r0
        load r2, -0.0
        make_key r3, r2..r2
        make_row r4, r1..r2
        put c0, r3, r4
        seek_eq c0, r3, done
        key r3, c0
        value r4, c0
        key_column r5, r3, 0
        column r6, r4, 0
        column r7, r4, 1
        emit r3..r7
done:   commit

.program overflow
.reg r0 float
.reg r1 float
        load r0, 1e308
        load r1, 10.0
        mul r0, r0, r1

.program underflow
.reg r0 float
        load r0, 1e-300
        mul r0, r0, r0

.program div_by_zero
.reg r0 float
.reg r1 float
        load r0, 1.0
        load r1, 0.0
        div r0, r0, r1

.program nan_div_zero
; NaN in, NaN out: only a number divided by zero is an error.
.reg r0 float
.reg r1 float
        load r0, nan
        load r1, 0.0
        div r0, r0, r1
        emit r0..r0

.program int_plus_float
.reg r0 int
.reg r1 float
        load r0, 1
        load r1, 0.5
        add r1, r0, r1

.program float_rem
.reg r0 float
        load r0, 7.5
        rem r0, r0, r0

.program int_below_float
; Comparison follows the key order (spec 3.2.1): every int is below
; every float. A front end that means 1 > 0.5 casts first.
.reg r0 int
.reg r1 float
.reg r2 bool
.reg r3 float
.reg r4 bool
        load r0, 1
        load r1, 0.5
        lt r2, r0, r1
        cast r3, r0
        gt r4, r3, r1
        emit r2..r4
