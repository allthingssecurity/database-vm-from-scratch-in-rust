; Ten orders, numbered 1 to 10, each with a row (number): a counted loop
; that puts one order per pass.
.program orders
.reg r0 int             ; the order number
.reg r1 int             ; passes left after this one
.reg r2 int             ; 1
.reg r3 bytes           ; key
.reg r4 bytes           ; row
.cursor c0 kv write

        begin write
        open c0
        load r0, 1
        load r2, 1
        load r1, 9
again:  make_key r3, r0..r0
        make_row r4, r0..r0
        put c0, r3, r4
        add r0, r0, r2
        loop r1, again          ; back, nine more times
        commit
