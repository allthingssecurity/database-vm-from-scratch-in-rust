; Follows the first follow of a user, then the first of that user, and
; so on: a walk with no bound. The jump back is not a cursor's step, so
; the verifier refuses the program; run without it, the walk goes round
; the first cycle it meets until the fuel is gone.
.program chase
.param r0 int           ; the user to start from
.reg r1 bytes
.cursor c0 follows read
.sorter c1

        begin read
        open c0
again:  expand c1, c0, r0       ; the user's follows, in a sorter
        first c1, done          ; none: the walk ends
        key r1, c1
        key_column r0, r1, 1    ; the first one they follow
        emit r0..r0
        jump again
done:   halt
