; A new session: token -> (user, expires), in a write transaction.
; `insert` refuses a token that is already there (error 23505).
.program insert
.param r0 text          ; token
.param r1 int           ; user
.param r2 timestamp     ; expires
.reg r3 bytes           ; the key
.reg r4 bytes           ; the row
.cursor c0 kv write

        begin write
        open c0
        make_key r3, r0..r0
        make_row r4, r1..r2
        insert c0, r3, r4
        commit
        halt
