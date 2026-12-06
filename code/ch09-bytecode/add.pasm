; c = a + b on platodb's register machine: one instruction names both
; operands and the destination.
.program add
.param r0 int           ; a
.param r1 int           ; b
.reg r2 int             ; c
        add r2, r0, r1
        emit r2..r2
