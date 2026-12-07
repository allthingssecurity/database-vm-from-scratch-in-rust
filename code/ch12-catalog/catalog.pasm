; A program that tries to write the catalog: it would make a keyspace
; whose root page is any number it likes. The verifier refuses it.
.program forge
.reg r0 bytes
.reg r1 bytes
.cursor c0 catalog write
        begin write
        open c0
        load r0, x'30736573'
        load r1, x'00'
        put c0, r0, r1
        halt
