; Chapter 15: the hash table (spec 2.3.2), a cursor on no keyspace like
; the sorter. `put` adds a pair; `seek_eq` finds the first pair under a
; key and `next` the others under the same key; `next_batch` moves to
; the next batch when the pairs did not fit in query memory (4,096
; bytes in the suite) and were split into batches on disk.
.program probe
.reg r0 int             ; n
.reg r1 int             ; n % 4, the key
.reg r2 bytes
.reg r3 bytes
.reg r4 int             ; passes left
.reg r5 int             ; 1
.reg r6 int             ; 4
.reg r7 int             ; the key probed
.reg r8 int
.hash c0
        begin read
        open c0
        load r0, 1
        load r5, 1
        load r6, 4
        load r4, 9
fill:   rem r1, r0, r6
        make_key r2, r1..r1
        make_row r3, r0..r0
        put c0, r2, r3
        add r0, r0, r5
        loop r4, fill           ; n = 1 .. 10
        load r7, 0
        load r4, 4
probe:  make_key r2, r7..r7
        seek_eq c0, r2, miss    ; keys 0 .. 4; no n has n % 4 = 4
same:   value r3, c0
        column r8, r3, 0
        emit r7..r8             ; the pairs of one key, in the order put
        next c0, same
miss:   add r7, r7, r5
        loop r4, probe
        halt

.program batches
.reg r0 int             ; n
.reg r1 int
.reg r2 bytes
.reg r3 bytes
.reg r4 int             ; passes left
.reg r5 int             ; 1
.reg r6 int             ; 300
.reg r7 text
.reg r8 int             ; probes left
.reg r9 int             ; pairs found
.reg r10 int            ; sum of n found
.reg r11 int
.reg r12 int            ; passes
.hash c0
        begin read
        open c0
        load r0, 1
        load r5, 1
        load r6, 300
        load r7, 'a row long enough that 600 of them fill 4,096 bytes many times'
        load r4, 599
fill:   rem r1, r0, r6
        make_key r2, r1..r1
        make_row r3, r0..r1
        put c0, r2, r3
        add r0, r0, r5
        loop r4, fill           ; n = 1 .. 600, two under each key
        load r9, 0
        load r10, 0
        load r11, 0
pass:   add r11, r11, r5
        load r1, 0
        load r8, 299
probe:  make_key r2, r1..r1
        seek_eq c0, r2, miss    ; in this pass only if in this batch
same:   value r3, c0
        column r12, r3, 0
        add r10, r10, r12
        add r9, r9, r5
        next c0, same
miss:   add r1, r1, r5
        loop r8, probe          ; keys 0 .. 299, every pass
        next_batch c0, pass
        emit r9..r11            ; 600 pairs, 1 + ... + 600, the passes
        halt

.program first
.reg r0 bytes
.hash c0
        begin read
        open c0
        first c0, done          ; a hash table has no order: 42809
done:   halt

.program next_batch_sorter
.sorter c0
        begin read
        open c0
top:    next_batch c0, top      ; 42809: a sorter has no batches
        halt

.program put_after_probe
.reg r0 bytes
.hash c0
        begin read
        open c0
        load r0, x'01'
        put c0, r0, r0
        seek_eq c0, r0, done
        put c0, r0, r0          ; 55000: no pairs once probed
done:   halt
