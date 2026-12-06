; Transactions (spec 8.2.8, 8.2.9, 11.1): a failed program leaves
; nothing behind; writes need a write transaction and a write cursor.
.program insert_one
.reg r0 int             ; stays NULL
.reg r1 bytes
.reg r2 bytes
.cursor c0 kv write
        begin write
        open c0
        make_key r1, r0..r0     ; the key (NULL)
        make_row r2, r0..r0
        insert c0, r1, r2
        commit

.program two_writes_one_fails
.reg r0 int
.reg r1 bytes
.reg r2 bytes
.reg r3 bytes
.reg r4 int             ; stays NULL
.cursor c0 kv write
        begin write
        open c0
        load r0, 7
        make_key r1, r0..r0
        make_row r2, r0..r0
        put c0, r1, r2          ; key 7: written, then undone
        make_key r3, r4..r4     ; r4 is NULL: the key (NULL) again
        insert c0, r3, r2       ; exists: 23505, roll back

.program what_remains
.reg r0 bytes
.reg r1 int
.cursor c0 kv read
        begin read
        open c0
        first c0, done
loop:   key r0, c0
        key_column r1, r0, 0
        emit r1..r1
        next c0, loop
done:   halt

.program halt_commits
.reg r0 int
.reg r1 bytes
.cursor c0 kv write
        begin write
        open c0
        load r0, 8
        make_key r1, r0..r0
        put c0, r1, r1
        halt                    ; the open transaction commits

.program read_only
.cursor c0 kv write
        begin read
        open c0

.program read_cursor_writes
.reg r0 bytes
.cursor c0 kv read
        begin write
        open c0
        delete c0, r0

.program no_transaction
.cursor c0 kv read
        open c0

.program begin_twice
        begin read
        begin read

.program commit_without_begin
        commit
