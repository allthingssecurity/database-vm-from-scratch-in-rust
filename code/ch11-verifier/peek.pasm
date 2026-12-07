; Looks up one session and returns its row. Asked for debugging output,
; it also reads the key under c1, a cursor it never opens. Every test
; that leaves debug off passes.
.program peek
.param r0 text          ; token
.param r1 bool          ; debug
.reg r2 bytes
.reg r3 bytes
.cursor c0 kv read
.cursor c1 kv read

        begin read
        open c0
        make_key r2, r0..r0
        seek_eq c0, r2, done    ; no such session: nothing to show
        value r3, c0
        emit r3..r3
        jump_if_not r1, done
        key r2, c1              ; c1 was never opened
        emit r2..r2
done:   halt
