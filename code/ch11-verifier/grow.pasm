; Renumbers every order: order k becomes order k + 1000. The cursor
; meets the renumbered orders again further on, and renumbers them
; again: the Halloween problem, in nine instructions.
.program grow
.reg r0 bytes           ; key
.reg r1 bytes           ; row
.reg r2 int             ; order number
.reg r3 int             ; 1000
.reg r4 bytes           ; the new key
.cursor c0 kv write

        begin write
        open c0
        load r3, 1000
        first c0, done
again:  key r0, c0
        value r1, c0
        key_column r2, r0, 0
        add r2, r2, r3
        make_key r4, r2..r2
        delete c0, r0
        put c0, r4, r1
        next c0, again          ; meets k + 1000 later on
done:   commit
