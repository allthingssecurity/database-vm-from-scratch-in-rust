; The verifier (spec 10) and fuel (spec 11.10). Programs that must be
; rejected before they run, each with the rule it breaks; programs that
; pass, and what fuel does to the ones whose loops the data decides.
; The suite's host gives every run fuel for 100,000 instructions.
.program counted
.reg r0 int             ; passes left
.reg r1 int
        load r0, 2
        load r1, 7
again:  emit r0..r1
        loop r0, again          ; three passes: r0 = 2, 1, 0

.program back_jump
again:  nop
        jump again              ; no counter, no cursor: forever

.program second_door
.reg r0 int
.reg r1 bool            ; NULL, but the verifier sees both paths
        load r0, 3
        jump_if r1, middle
top:    nop
middle: nop
        loop r0, top

.program counter_written
.reg r0 int
.reg r1 int
        load r0, 3
        load r1, 1
again:  add r0, r0, r1          ; counts up: the loop never ends
        loop r0, again

.program counter_reset
.reg r0 int
again:  load r0, 3              ; back to 3 on every pass
        loop r0, again

.program counter_param
.param r0 int
again:  loop r0, again          ; the caller picks the count

.program jump_if_int
.reg r0 int
        jump_if r0, done
done:   halt

.program maybe_open
.reg r0 bool
.reg r1 bytes
.cursor c0 kv read
        begin read
        jump_if r0, skip
        open c0
skip:   first c0, done          ; open on one path only
        key r1, c0
done:   halt

.program maybe_read_only
.reg r0 bool
.cursor c0 kv write
        jump_if r0, w
        begin read
        jump go
w:      begin write
go:     open c0

.program next_unpositioned
.cursor c0 kv read
        begin read
        open c0
        next c0, done           ; open, but on no key yet
done:   halt

.program null_key
.reg r0 bytes           ; never written: NULL
.cursor c0 kv read
        begin read
        open c0
        seek_ge c0, r0, done
done:   halt

.program null_checked
.reg r0 bytes
.reg r1 bytes
.reg r2 text
.cursor c0 kv read
        make_row r1, r0..r0     ; a row of one NULL
        column r0, r1, 0        ; what the row holds: the data decides
        begin read
        open c0
        jump_if_null r0, none   ; past here r0 is not NULL
        seek_ge c0, r0, none
none:   load r2, 'no key'
        emit r2..r2

.program deleted_key
.reg r0 int
.reg r1 bytes
.reg r2 bytes
.reg r3 bytes
.reg r4 int
.cursor c0 kv write
        begin write
        open c0
        load r0, 1
        make_key r1, r0..r0
        put c0, r1, r1
        first c0, done
        delete c0, r1           ; the key c0 stands on
        key r2, c0              ; the key it stood on
        key_column r4, r2, 0
        value r3, c0            ; gone: NULL
        emit r4..r4
        emit r3..r3
done:   halt

.program halloween
.reg r0 int
.reg r1 bytes
.reg r2 bytes
.reg r3 int
.cursor c0 kv write
        begin write
        open c0
        load r0, 1
        load r3, 1
        make_key r1, r0..r0
        put c0, r1, r1
        first c0, done
again:  key r2, c0
        key_column r0, r2, 0
        add r0, r0, r3
        make_key r1, r0..r0
        put c0, r1, r1          ; one key further on: the scan never ends
        next c0, again
done:   commit

.program what_remains
.reg r0 bytes
.reg r1 int
.cursor c0 kv read
        begin read
        open c0
        first c0, done
again:  key r0, c0
        key_column r1, r0, 0
        emit r1..r1
        next c0, again
done:   halt

.program long_count
.reg r0 int
        load r0, 1000000000000
again:  loop r0, again          ; counted, but far beyond the fuel
