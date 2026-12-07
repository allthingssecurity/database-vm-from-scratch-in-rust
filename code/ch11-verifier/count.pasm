; The first three sessions from a token on, like SQL's LIMIT 3. The jump
; back is a counted loop, so the verifier bounds every run without
; looking at the data; the cursor steps forward.
.program count
.param r0 text          ; from
.reg r1 bytes
.reg r2 bytes
.reg r3 text
.reg r4 int             ; sessions still to show, after this one
.cursor c0 kv read

        begin read
        open c0
        load r4, 2
        make_key r1, r0..r0
        seek_ge c0, r1, done
again:  key r2, c0
        key_column r3, r2, 0
        emit r3..r3
        next c0, step           ; forward, if there is another key
        jump done
step:   loop r4, again          ; back, at most twice
done:   halt
