; Deletes the sessions that expired before a moment. Its author began a
; read transaction; nothing complains until the first expired session.
.program sneak
.param r0 timestamp     ; delete what expired before this
.reg r1 bytes           ; key
.reg r2 bytes           ; row
.reg r3 timestamp       ; expires
.reg r4 bool
.cursor c0 kv read
.cursor c1 kv write

        begin read
        open c0
        first c0, done
again:  value r2, c0
        column r3, r2, 1
        lt r4, r3, r0
        jump_if_not r4, skip
        key r1, c0
        open c1                 ; a write cursor, in a read transaction
        delete c1, r1
skip:   next c0, again
done:   halt
