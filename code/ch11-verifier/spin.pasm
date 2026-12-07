; Waits for a session to appear: looks it up, and if it is not there,
; looks again. In a snapshot nothing appears, so it never stops.
.program spin
.param r0 text          ; token
.reg r1 bytes
.reg r2 bytes
.cursor c0 kv read

        begin read
        open c0
        make_key r1, r0..r0
again:  seek_eq c0, r1, again   ; not there yet: try again
        value r2, c0
        emit r2..r2
