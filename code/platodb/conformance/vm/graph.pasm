; Chapter 17: graphs. An edge is a key (source, destination) with its
; properties as the value, so the edges of one vertex are the keys that
; start with that vertex's key. The second intrinsic, `expand cs, ce, r`
; (spec 9.3), puts every such key of ce's keyspace, with its value, into
; sorter cs, in key order; `first`, `next`, `key` and `value` then read
; them. Its reference program is a loop of core instructions.
.program edges
.reg r0 int             ; source
.reg r1 int             ; destination
.reg r2 int             ; since
.reg r3 bytes
.reg r4 bytes
.reg r5 text
.reg r6 text
.cursor c0 kv write
        begin write
        open c0
        load r2, 2020
        load r0, 1
        load r1, 2
        make_key r3, r0..r1
        make_row r4, r2..r2
        put c0, r3, r4
        load r1, 3
        make_key r3, r0..r1
        put c0, r3, r4
        load r0, 2
        make_key r3, r0..r1     ; 2 -> 3
        put c0, r3, r4
        load r0, 3
        load r1, 1
        load r2, 2026
        make_key r3, r0..r1     ; 3 -> 1: a cycle 1 -> 3 -> 1
        make_row r4, r2..r2
        put c0, r3, r4
        load r1, 4
        make_key r3, r0..r1
        put c0, r3, r4
        load r0, 10
        load r1, 1
        make_key r3, r0..r1     ; 10 -> 1: not an edge of 1
        put c0, r3, r4
        load r5, 'a'
        load r6, 'b'
        make_key r3, r5..r6     ; 'a' -> 'b'
        put c0, r3, r4
        load r5, 'ab'
        load r6, 'c'
        make_key r3, r5..r6     ; 'ab' -> 'c': its key starts with
        put c0, r3, r4          ; the bytes of 'a', not with ('a')
        commit

.program out_of_1
.reg r0 int
.reg r1 bytes
.reg r2 int             ; the destination
.reg r3 int             ; since
.reg r4 bytes
.cursor c0 kv read
.sorter c1
        load r0, 1
        begin read
        open c0
        expand c1, c0, r0       ; 1 -> 2, 1 -> 3; not 10 -> 1
        first c1, done
top:    key r1, c1
        key_column r2, r1, 1
        value r4, c1
        column r3, r4, 0
        emit r2..r3
        next c1, top
done:   halt

.program out_of_a
.reg r0 text
.reg r1 bytes
.reg r2 text
.cursor c0 kv read
.sorter c1
        load r0, 'a'
        begin read
        open c0
        expand c1, c0, r0       ; 'a' -> 'b' only (spec 3.2.6)
        first c1, done
top:    key r1, c1
        key_column r2, r1, 1
        emit r2..r2
        next c1, top
done:   halt

.program none
.reg r0 int
.reg r1 int
.cursor c0 kv read
.sorter c1
        load r0, 9
        begin read
        open c0
        expand c1, c0, r0       ; no edges of 9
        first c1, empty
        halt
empty:  emit r0..r0
        expand c1, c0, r1       ; nor of NULL
        first c1, done
        emit r1..r1
done:   halt

.program two_hops
.reg r0 int
.reg r1 bytes
.reg r2 int             ; one hop
.reg r3 int             ; two hops
.cursor c0 kv read      ; one cursor on the edges serves both hops
.sorter c1
.sorter c2
        load r0, 1
        begin read
        open c0
        expand c1, c0, r0
        first c1, done
hop1:   key r1, c1
        key_column r2, r1, 1
        expand c2, c0, r2       ; refilled for every vertex of hop 1
        first c2, next1
hop2:   key r1, c2
        key_column r3, r1, 1
        emit r2..r3             ; walks 1 -> 2 -> 3, 1 -> 3 -> 1, 1 -> 3 -> 4
        next c2, hop2
next1:  next c1, hop1
done:   halt

.program not_a_sorter
.reg r0 int
.cursor c0 kv read
.cursor c1 kv read
        begin read
        open c0
        open c1
        expand c1, c0, r0       ; 42809: the pairs go into a sorter
        halt

.program from_a_sorter
.reg r0 int
.sorter c0
.sorter c1
        begin read
        open c0
        expand c1, c0, r0       ; 42809: edges come from a keyspace
        halt

.program closed
.reg r0 int
.cursor c0 kv read
.sorter c1
        begin read
        expand c1, c0, r0       ; 24000: c0 was never opened
        halt

.program no_txn
.reg r0 int
.cursor c0 kv read
.sorter c1
        expand c1, c0, r0       ; 25P01: no transaction
        halt

.program edge_cursor_after
.reg r0 int
.reg r1 bytes
.cursor c0 kv read
.sorter c1
        load r0, 1
        begin read
        open c0
        expand c1, c0, r0
        key r1, c0              ; 24000: the walk may have run off the end
        halt
