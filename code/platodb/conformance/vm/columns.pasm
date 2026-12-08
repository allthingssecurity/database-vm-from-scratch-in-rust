; Chapter 19: the column cursor (spec 2.3.4) and its instructions (spec
; 8.2.15). It stands on a group of rows of a table's column copy, which
; only the SQL front end and the host make (the sql/columns cases run
; them); here, what the verifier proves and the run refuses.
.program group_loop
.reg r0 int
.reg r1 text
.cursor c0 t_columns columns
        begin read
        open c0                 ; no keyspace t_columns here: 42P01
        first c0, done
top:    sel_count r0, c0
        row_first c0, next
row:    col r1, c0, 1
        emit r1..r1
        row_next c0, row
next:   next c0, top
done:   halt

.program not_a_copy
.reg r0 int
.cursor c0 catalog columns
        begin read
        open c0                 ; the catalog is no column copy: 42809
        halt

.program col_off_row
.reg r0 int
.cursor c0 t_columns columns
        begin read
        open c0
        first c0, done
top:    col r0, c0, 0           ; before row_first: on no row
        next c0, top
done:   halt

.program column_op_on_keyspace
.reg r0 int
.cursor c0 t read
        begin read
        open c0
        first c0, done
        sel_count r0, c0
done:   halt

.program keyspace_op_on_columns
.reg r0 bytes
.cursor c0 t_columns columns
        begin read
        open c0
        first c0, done
        key r0, c0
done:   halt

.program put_in_read
.reg r0 bytes
.cursor c0 t_columns columns
        begin read
        open c0
        load r0, x'00'
        col_put c0, r0, r0
        halt

.program write_and_scan
.reg r0 bytes
.cursor c0 t_columns columns
        begin write
        open c0
        load r0, x'00'
        col_delete c0, r0
        first c0, done
done:   halt

.program count_into_text
.reg r0 text
.cursor c0 t_columns columns
        begin read
        open c0
        first c0, done
        sel_count r0, c0        ; a count is an int
done:   halt
