; Registers keep their declared type (spec 2.2); rows and keys decode
; column by column (spec 8.2.6).
.program wrong_type
.reg r0 int
        load r0, 'text'

.program columns
.reg r0 int
.reg r1 text
.reg r2 bytes
.reg r3 int
.reg r4 text
.reg r5 int
        load r0, 7
        load r1, 'seven'
        make_row r2, r0..r1
        column r3, r2, 0
        column r4, r2, 1
        column r5, r2, 2        ; no third column: NULL
        emit r3..r5
        make_key r2, r0..r1
        key_column r3, r2, 0
        key_column r4, r2, 1
        emit r3..r4

.program row_into_int
.reg r0 text
.reg r1 bytes
.reg r2 int
        load r0, 'seven'
        make_row r1, r0..r0
        column r2, r1, 0        ; the data is text, r2 is int

.program not_a_row
.reg r0 bytes
.reg r1 int
        load r0, x'ff'
        column r1, r0, 0
