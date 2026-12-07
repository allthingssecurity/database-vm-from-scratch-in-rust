; Puts key (1), stands a cursor on it, deletes it, and reads the value
; under the cursor. Chapter 10's platodb panicked here (warstories-ch11);
; now the cursor stands on the hole the key left: `value` gives NULL.
.program del
.reg r0 int
.reg r1 bytes
.reg r2 bytes
.cursor c0 kv write

        begin write
        open c0
        load r0, 1
        make_key r1, r0..r0
        put c0, r1, r1
        first c0, done
        delete c0, r1
        value r2, c0            ; the key is gone: NULL
        emit r2..r2
done:   halt
