; The sessions whose token lies in [from, to) and that expire before a
; given moment: a range scan over the key-value tree with a filter.
; Each session is token -> (user, expires) (chapter 5).
.program scan
.param r0 text          ; from: the first token of the range
.param r1 text          ; to: the end of the range, not included
.param r2 timestamp     ; before: keep sessions that expire earlier
.reg r3 bytes           ; the key to start at
.reg r4 bytes           ; the key to stop at
.reg r5 bytes           ; the current key
.reg r6 bool            ; a test's result
.reg r7 bytes           ; the current row
.reg r8 text            ; token
.reg r9 int             ; user
.reg r10 timestamp      ; expires
.cursor c0 kv read

        begin read
        open c0
        make_key r3, r0..r0
        make_key r4, r1..r1
        seek_ge c0, r3, done    ; no key >= from: nothing to do
loop:   key r5, c0
        ge r6, r5, r4           ; keys compare as bytes (chapter 3)
        jump_if r6, done        ; past the range: stop
        value r7, c0
        column r10, r7, 1
        lt r6, r10, r2
        jump_if_not r6, skip    ; expires too late (or NULL): skip
        key_column r8, r5, 0
        column r9, r7, 0
        emit r8..r10
skip:   next c0, loop           ; jump back while there is a next key
done:   halt
