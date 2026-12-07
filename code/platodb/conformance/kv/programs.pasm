;  Programs for programs.kv.

.program read_catalog
; Every entry of the catalog: kind and name.
.reg r0 bytes
.reg r1 text
.reg r2 text
.cursor c0 catalog read
        begin read
        open c0
        first c0, done
again:  key r0, c0
        key_column r1, r0, 0
        key_column r2, r0, 1
        emit r1..r2
        next c0, again
done:   halt

.program write_catalog
; Would make a keyspace whose root page is any number at all.
.reg r0 bytes
.reg r1 bytes
.cursor c0 catalog write
        begin write
        open c0
        load r0, x'3000'
        load r1, x'3000'
        put c0, r0, r1
        halt

.program missing
.reg r0 bytes
.cursor c0 orders read
        begin read
        open c0
        first c0, done
done:   halt

.program two_keyspaces
; Moves a session to a new token in both keyspaces, in one transaction.
.param r0 text          ; old token
.param r1 text          ; new token
.reg r2 bytes           ; a key
.reg r3 bytes           ; the session's row
.reg r4 int             ; its user
.reg r5 text            ; a token
.reg r6 bytes           ; the empty row
.cursor c0 sessions write
.cursor c1 user_sessions write
        begin write
        open c0
        open c1
        make_key r2, r0..r0
        seek_eq c0, r2, done
        value r3, c0
        column r4, r3, 0
        delete c0, r2
        make_key r2, r1..r1
        put c0, r2, r3
        move r5, r0
        make_key r2, r4..r5
        delete c1, r2
        move r5, r1
        make_key r2, r4..r5
        load r6, x'00'
        put c1, r2, r6
        emit r4..r5
done:   halt

.program duplicate
.reg r0 bytes
.reg r1 bytes
.reg r2 text
.cursor c0 sessions write
        begin write
        open c0
        load r2, 'Qz'
        make_key r0, r2..r2
        make_row r1, r2..r2
        insert c0, r0, r1
        halt

.program wrong_row
; A row of the wrong shape, written past the front end: the store keeps
; any bytes, and the front end's programs find out when they read it.
.reg r0 bytes
.reg r1 bytes
.reg r2 text
.cursor c0 sessions write
        begin write
        open c0
        load r2, 'Qw'
        make_key r0, r2..r2
        make_row r1, r2..r2
        put c0, r0, r1
        halt
