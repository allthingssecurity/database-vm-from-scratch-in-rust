; Chapter 23: the group table (spec 2.3.5), hash aggregation, and the
; top-N sorter (spec 2.3.1). A group table keeps the registers its
; declaration names for each group; `group` makes a key's group current
; and jumps when the group was already there; `first` and `next` walk
; the groups in key order.
.program groups
.reg r0 int             ; n
.reg r1 int             ; the group: n * 7 % 3
.reg r2 bytes           ; its key
.reg r3 int             ; kept: the group's value
.reg r4 int             ; kept: rows
.reg r5 int             ; kept: sum of n, NULL until the first
.reg r6 int             ; passes left
.reg r7 int             ; 1
.reg r8 int             ; 7
.reg r9 int             ; 3
.reg r10 int            ; NULL
.reg r11 bytes
.group c0 r3 r4 r5
        begin read
        open c0
        load r0, 1
        load r6, 9
        load r7, 1
        load r8, 7
        load r9, 3
fill:   mul r1, r0, r8
        rem r1, r1, r9
        make_key r2, r1..r1
        group c0, r2, old
        move r3, r1             ; a new group: its value, no rows yet
        load r4, 0
        move r5, r10
old:    add r4, r4, r7
        jump_if_null r5, first
        add r5, r5, r0
        jump next
first:  move r5, r0
next:   add r0, r0, r7
        loop r6, fill           ; n = 1 .. 10
        first c0, done
read:   key r11, c0
        emit r3..r5             ; in key order: groups 0, 1, 2
        next c0, read
done:   halt

.program top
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
.sorter c0 top 4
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
        emit r8..r9             ; the first 4 of program ties of sorter.pasm
        next c0, read
done:   halt

.program top_none
.reg r0 bytes
.sorter c0 top 0
        begin read
        open c0
        make_key r0, r0..r0
        put c0, r0, r0
        first c0, done
        emit r0..r0
done:   halt

.program group_value
; A group table has no values to read: its groups live in registers.
.reg r0 bytes
.reg r1 bytes
.group c0 r1
        begin read
        open c0
        make_key r0, r0..r0
        group c0, r0, on
on:     value r1, c0
        halt

.program group_null_key
.reg r0 bytes
.reg r1 int
.group c0 r1
        begin read
        open c0
        group c0, r0, on
on:     halt

.program group_on_sorter
.reg r0 bytes
.sorter c0
        begin read
        open c0
        make_key r0, r0..r0
        group c0, r0, on
on:     halt

.program group_keeps_key
; The registers a group keeps may be NULL after `group`: one of them
; cannot be used as a key.
.reg r0 bytes
.reg r1 bytes
.group c0 r1
.sorter c1
        begin read
        open c0
        open c1
        make_key r0, r0..r0
        make_key r1, r0..r0
        group c0, r0, on
on:     put c1, r1, r1
        halt

.program group_after_first
; Once first has read the groups, a group table takes no more rows,
; as a sorter takes no more pairs: 55000.
.reg r0 bytes
.reg r1 int
.group c0 r1
        begin read
        open c0
        make_key r0, r1..r1
        group c0, r0, old
        load r1, 1
old:    first c0, done
        group c0, r0, done
done:   halt
