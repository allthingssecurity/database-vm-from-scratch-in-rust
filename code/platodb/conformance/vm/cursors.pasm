; Cursors over keys 1 to 5 (spec 2.3, 8.2.7). Each case runs on the
; database the earlier cases of this file left.
.program setup
.reg r0 int             ; n
.reg r1 bytes
.reg r2 bytes
.reg r3 int             ; 1
.reg r4 int             ; passes left after this one
.cursor c0 kv write
        begin write
        open c0
        load r0, 1
        load r3, 1
        load r4, 4
again:  make_key r1, r0..r0
        make_row r2, r0..r0
        put c0, r1, r2
        add r0, r0, r3
        loop r4, again          ; a counted loop (chapter 11): n = 1 .. 5
        commit

.program forward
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

.program backward
.reg r0 bytes
.reg r1 int
.cursor c0 kv read
        begin read
        open c0
        last c0, done
loop:   value r0, c0
        column r1, r0, 0
        emit r1..r1
        prev c0, loop
done:   halt

.program seeks
.reg r0 int
.reg r1 bytes
.reg r2 bytes
.reg r3 int
.reg r4 text
.cursor c0 kv read
        begin read
        open c0
        load r0, 3
        make_key r1, r0..r0
        seek_ge c0, r1, a       ; lands on 3
        key r2, c0
        key_column r3, r2, 0
        emit r3..r3
a:      load r0, 9
        make_key r1, r0..r0
        seek_le c0, r1, b       ; no 9: lands on 5
        key r2, c0
        key_column r3, r2, 0
        emit r3..r3
b:      seek_eq c0, r1, c       ; no 9: jumps
        load r4, 'found 9'
        emit r4..r4
c:      load r0, 4
        make_key r1, r0..r0
        seek_eq c0, r1, d
        key r2, c0
        key_column r3, r2, 0
        emit r3..r3
d:      load r0, 6
        make_key r1, r0..r0
        seek_ge c0, r1, e       ; nothing >= 6: jumps
        load r4, 'found >= 6'
        emit r4..r4
e:      halt

.program after_failed_seek
.reg r0 int
.reg r1 bytes
.reg r2 bytes
.cursor c0 kv read
        begin read
        open c0
        load r0, 9
        make_key r1, r0..r0
        seek_eq c0, r1, gone
gone:   key r2, c0              ; a failed seek leaves no key: error
        halt

.program not_open
.reg r0 bytes
.cursor c0 kv read
        begin read
        key r0, c0
        halt
