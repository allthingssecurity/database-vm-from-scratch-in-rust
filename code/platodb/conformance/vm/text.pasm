; Text (spec 11.4, 11.7): compared by UTF-8 bytes, which is code point
; order, in every locale on every platform; NOCASE folds only A to Z.
.program binary_order
.reg r0 text
.reg r1 text
.reg r2 bool
.reg r3 bool
.reg r4 bool
.reg r5 bool
        load r0, 'Z'
        load r1, 'a'
        lt r2, r0, r1           ; 'Z' (5a) < 'a' (61)
        load r0, 'a'
        load r1, 'B'
        lt r3, r0, r1           ; 'a' < 'B' is false
        load r0, 'é'
        load r1, 'f'
        gt r4, r0, r1           ; 'é' (c3 a9) > 'f' (66)
        load r0, '1-1'
        load r1, '11'
        lt r5, r0, r1           ; '-' (2d) < '1' (31)
        emit r2..r5

.program nocase
; NOCASE is lower_ascii on both sides, then the binary order.
.reg r0 text
.reg r1 text
.reg r2 text
.reg r3 text
.reg r4 bool
.reg r5 bool
.reg r6 bool
.reg r7 bool
        load r0, 'PUNE'
        lower_ascii r2, r0
        load r1, 'pune'
        eq r4, r2, r1           ; 'PUNE' = 'pune' under NOCASE
        load r0, 'ÉCOLE'
        lower_ascii r2, r0      ; 'École': É is not ASCII
        load r1, 'école'
        eq r5, r2, r1
        load r0, '_'
        load r1, 'A'
        gt r6, r0, r1           ; binary: '_' (5f) > 'A' (41)
        lower_ascii r3, r1
        lt r7, r0, r3           ; NOCASE: '_' (5f) < 'a' (61)
        emit r2..r7

.program length
; Characters for text, bytes for bytes.
.reg r0 text
.reg r1 bytes
.reg r2 int
.reg r3 int
.reg r4 int
        load r0, 'é'
        length r2, r0
        load r1, x'c3a9'
        length r3, r1
        load r0, '漢字'
        length r4, r0
        emit r2..r4

.program key_too_long
; A key is at most 512 bytes (spec 3.5): 520 letters make 523.
.reg r0 text
.reg r1 bytes
        load r0, 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx'
        make_key r1, r0..r0

.program not_utf8
; A row whose text is not UTF-8 (c3 28) does not decode.
.reg r0 bytes
.reg r1 text
        load r0, x'010502c328'
        column r1, r0, 0
