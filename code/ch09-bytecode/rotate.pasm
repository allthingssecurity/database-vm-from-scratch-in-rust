; Give a session a new token: delete the old key and insert the same row
; under the new one. Both writes happen, or neither: if the new token is
; taken, `insert` fails and the transaction is rolled back.
.program rotate
.param r0 text          ; the old token
.param r1 text          ; the new token
.reg r2 bytes           ; old key
.reg r3 bytes           ; new key
.reg r4 bytes           ; the row
.reg r5 text            ; for the output: the token
.reg r6 int             ; user
.reg r7 timestamp       ; expires
.cursor c0 kv write

        begin write
        open c0
        make_key r2, r0..r0
        seek_eq c0, r2, missing ; no such session: change nothing
        value r4, c0
        delete c0, r2
        make_key r3, r1..r1
        insert c0, r3, r4
        commit
        move r5, r1
        column r6, r4, 0
        column r7, r4, 1
        emit r5..r7
        halt
missing:
        rollback
        halt
