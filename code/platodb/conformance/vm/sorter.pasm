; Chapter 14: the sorter (spec 2.3.1), the key and text instructions,
; fail, and the first intrinsic, index_seek (spec 9.2). The suite's sort
; memory is 4,096 bytes (spec 14.2), so `spill` writes sorted runs to
; scratch files and merges them.
.program ties
.reg r0 int             ; n
.reg r1 int             ; n * 7 % 5, the key
.reg r2 bytes
.reg r3 bytes
.reg r4 int             ; passes left
.reg r5 int             ; 1
.reg r6 int             ; 7
.reg r7 int             ; 5
.reg r8 int
.reg r9 int
.sorter c0
        begin read
        open c0
        load r0, 1
        load r5, 1
        load r6, 7
        load r7, 5
        load r4, 9
fill:   mul r1, r0, r6
        rem r1, r1, r7
        make_key r2, r1..r1
        make_row r3, r0..r0
        put c0, r2, r3
        add r0, r0, r5
        loop r4, fill           ; n = 1 .. 10
        first c0, done
read:   key r2, c0
        key_column r8, r2, 0
        value r3, c0
        column r9, r3, 0
        emit r8..r9             ; equal keys in the order they were put
        next c0, read
done:   halt

.program spill
.reg r0 int             ; n
.reg r1 int
.reg r2 bytes           ; key
.reg r3 bytes
.reg r4 int             ; passes left
.reg r5 int             ; 1
.reg r6 int             ; 7919
.reg r7 int             ; 1000
.reg r8 text
.reg r9 bytes           ; the previous key
.reg r10 bool
.reg r11 int            ; pairs read
.reg r12 int            ; sum of n
.reg r13 int
.sorter c0
        begin read
        open c0
        load r0, 1
        load r5, 1
        load r6, 7919
        load r7, 1000
        load r8, 'a row long enough that 600 of them fill 4,096 bytes many times'
        load r4, 599
fill:   mul r1, r0, r6
        rem r1, r1, r7
        make_key r2, r1..r1
        make_row r3, r0..r1
        put c0, r2, r3
        add r0, r0, r5
        loop r4, fill           ; n = 1 .. 600
        load r9, x''
        load r11, 0
        load r12, 0
        first c0, done
read:   key r2, c0
        ge r10, r2, r9          ; never smaller than the key before
        jump_if_not r10, bad
        move r9, r2
        value r3, c0
        column r13, r3, 0
        add r12, r12, r13
        add r11, r11, r5
        next c0, read
done:   emit r11..r12           ; 600 pairs, and 1 + ... + 600 = 180300
        halt
bad:    emit r9..r9

.program descending
.reg r0 int
.reg r1 int
.reg r2 bytes
.reg r3 bytes
.reg r4 bytes
.reg r5 bytes
.reg r6 int
.reg r7 int
.sorter c0
        begin read
        open c0
        load r0, 1
        load r1, 10
        make_key r2, r0..r0
        make_key r3, r1..r1
        desc_key r3, r3
        concat r2, r2, r3       ; (1 asc, 10 desc)
        make_row r5, r0..r1
        put c0, r2, r5
        load r1, 20
        make_key r2, r0..r0
        make_key r3, r1..r1
        desc_key r3, r3
        concat r2, r2, r3       ; (1 asc, 20 desc): before (1, 10)
        make_row r5, r0..r1
        put c0, r2, r5
        load r0, 0
        make_key r2, r0..r0
        make_key r3, r1..r1
        desc_key r3, r3
        concat r2, r2, r3       ; (0 asc, 20 desc): first of all
        make_row r5, r0..r1
        put c0, r2, r5
        first c0, done
read:   value r4, c0
        column r6, r4, 0
        column r7, r4, 1
        emit r6..r7
        key r4, c0
        key_column r6, r4, 1    ; a descending part decodes as itself
        emit r6..r6
        next c0, read
done:   halt

.program text
.reg r0 text
.reg r1 text
.reg r2 text
.reg r3 bool
.reg r4 bool
.reg r5 bool
.reg r6 int
.reg r7 timestamp
.reg r8 float
        load r0, 'Pune'
        load r1, 'Pu'
        concat r2, r0, r1
        starts_with r3, r2, r1
        load r1, '%neP_'
        like r4, r2, r1
        load r1, 'P\\%'
        like r5, r0, r1
        emit r2..r5             ; 'PunePu', true, true, false
        load r0, ' 42 '
        cast r6, r0
        load r0, '2026-12-02 10:30'
        cast r7, r0
        load r0, '-0.5e1'
        cast r8, r0
        emit r6..r8
        load r0, '4 2'
        cast r6, r0             ; 22P02: only the value says
        halt

.program fails
.reg r0 int
        load r0, 1
        fail '23514', 'new row for relation "t" violates check constraint "positive"'
        emit r0..r0

.program fail_code
        fail '42000', 'a code fail does not raise'

.program sorter_seek
.reg r0 bytes
.sorter c0
        begin read
        open c0
        load r0, x''
        seek_ge c0, r0, done    ; a sorter has no seek: 42809
done:   halt

.program put_after_read
.reg r0 bytes
.sorter c0
        begin read
        open c0
        load r0, x'01'
        put c0, r0, r0
        first c0, done
        put c0, r0, r0          ; 55000: no pairs once read
done:   halt

.program index_setup
.reg r0 int             ; n
.reg r1 bytes
.reg r2 bytes
.reg r3 int             ; passes left
.reg r4 int             ; 1
.reg r5 text
.reg r6 bytes
.reg r7 int
.reg r8 int             ; 10
.cursor c0 kv write
        begin write
        open c0
        load r0, 1
        load r4, 1
        load r8, 10
        load r5, 'ix'
        load r3, 2
rows:   make_key r1, r0..r0     ; the "table": n -> (10 n)
        mul r7, r0, r8
        make_row r2, r7..r7
        put c0, r1, r2
        add r0, r0, r4
        loop r3, rows           ; n = 1 .. 3
        load r0, 3
        load r3, 2
ixs:    make_key r1, r0..r0     ; the "index": ('ix', -n) -> (key of n)
        make_row r6, r1..r1
        neg r7, r0
        make_key r1, r5..r5
        make_key r2, r7..r7
        concat r1, r1, r2
        put c0, r1, r6
        sub r0, r0, r4
        loop r3, ixs            ; n = 3, 2, 1
        load r0, 9              ; an entry for a row that is not there
        make_key r1, r0..r0
        make_row r6, r1..r1
        load r7, 0
        make_key r1, r5..r5
        make_key r2, r7..r7
        concat r1, r1, r2
        put c0, r1, r6
        commit

.program index_walk
.reg r0 text
.reg r1 bytes           ; the prefix
.reg r2 bytes
.reg r3 bool
.reg r4 bytes
.reg r5 int
.cursor c0 kv read      ; the table
.cursor c1 kv read      ; the index
        load r0, 'ix'
        begin read
        open c0
        open c1
        make_key r1, r0..r0
        seek_ge c1, r1, done
top:    key r2, c1
        starts_with r3, r2, r1
        jump_if_not r3, done
        index_seek c0, c1, miss ; the row the entry names, or miss
        value r4, c0
        column r5, r4, 0
        emit r5..r5             ; 30, 20, 10; the entry for 9 misses
miss:   next c1, top
done:   halt

.program index_sorter
.reg r0 bytes
.cursor c0 kv read
.sorter c1
        begin read
        open c0
        open c1
        first c0, done
        index_seek c1, c0, done ; 42809: a sorter is no table
done:   halt
