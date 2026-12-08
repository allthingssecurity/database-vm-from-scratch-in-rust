; Chapter 16: documents. The json type holds a document's binary
; encoding (spec 3.3); an item cursor (spec 2.3.3) holds the items a
; SQL/JSON path selects from one document. `json_path` fills it,
; `first`, `next` and `value` read it, `json_one` takes its one item,
; `json_scalar` makes a JSON scalar a SQL value and `json_wrap` puts the
; items in an array (spec 8.2.12). An error jumps to the label; a label
; that is the next instruction raises it instead.
.program links
.reg r0 json            ; the document
.reg r1 json            ; one item
.reg r2 text
.const k0 json'{"name": "Kalo", "age": 31, "links": [{"kind": "github", "url": "g/k"}, {"kind": "blog", "url": "b/k"}]}'
.items c0 '$.links[*].kind'
        load r0, k0
        json_path c0, r0, done
        first c0, done
item:   value r1, c0
        json_scalar r2, r1, done ; the item "github" as the text github
        emit r1..r2
        next c0, item
done:   halt

.program value
.reg r0 json
.reg r1 json
.reg r2 int
.reg r3 text
.reg r4 float
.reg r5 bool
.const k0 json'{"age": 31, "zip": "411001", "score": 2.5, "ok": true, "none": null}'
.items c0 '$.age'
.items c1 '$.zip'
.items c2 '$.score'
.items c3 '$.ok'
.items c4 '$.none'
.items c5 '$.missing'
        load r0, k0
        json_path c0, r0, L1
L1:     json_one r1, c0, L2
L2:     json_scalar r2, r1, L3   ; 31
L3:     json_path c1, r0, L4
L4:     json_one r1, c1, L5
L5:     json_scalar r3, r1, L6   ; '411001' as text
L6:     emit r2..r3
        json_scalar r2, r1, L7   ; the string "411001" as an int
L7:     json_path c2, r0, L8
L8:     json_one r1, c2, L9
L9:     json_scalar r4, r1, L10  ; 2.5
L10:    json_path c3, r0, L11
L11:    json_one r1, c3, L12
L12:    json_scalar r5, r1, L13  ; true
L13:    emit r2..r2
        emit r4..r5
        json_path c4, r0, L14
L14:    json_one r1, c4, L15     ; the JSON null: an item
L15:    json_scalar r3, r1, L16  ; ... that is SQL's NULL
L16:    emit r1..r1
        emit r3..r3
        json_path c5, r0, L17
L17:    json_one r1, c5, L18     ; no item: NULL
L18:    emit r1..r1
        halt

; A JSON scalar that does not convert, or no scalar at all, jumps.
.program no_scalar
.reg r0 json
.reg r1 json
.reg r2 int
.reg r3 int
.const k0 json'{"score": 2.5, "tags": ["a"]}'
.items c0 '$.score'
.items c1 '$.tags'
        load r0, k0
        load r3, 0
        json_path c0, r0, L1
L1:     json_one r1, c0, L2
L2:     json_scalar r2, r1, bad1 ; 2.5 is no int
        halt
bad1:   emit r2..r3              ; NULL, 0
        json_path c1, r0, L3
L3:     json_one r1, c1, L4
L4:     json_scalar r2, r1, bad2 ; an array is no scalar
        halt
bad2:   load r3, 1
        emit r2..r3              ; NULL, 1
        halt

; The same with the label on the next instruction: the error is raised.
.program raise_scalar
.reg r0 json
.reg r1 int
.const k0 json'[1, 2]'
        load r0, k0
        json_scalar r1, r0, L1   ; 2203F
L1:     emit r1..r1

.program raise_convert
.reg r0 json
.reg r1 int
.const k0 json'"abc"'
        load r0, k0
        json_scalar r1, r0, L1   ; 22P02
L1:     emit r1..r1

; Lax mode forgives a missing member; strict mode makes it an error,
; which jumps, or is raised.
.program strict
.reg r0 json
.reg r1 json
.reg r2 int
.const k0 json'{"a": 1}'
.items c0 'lax $.b'
.items c1 'strict $.b'
        load r0, k0
        load r2, 0
        json_path c0, r0, err
        json_path c1, r0, err
        halt
err:    load r2, 1
        emit r2..r2              ; 1: strict jumped
        json_path c1, r0, L1     ; 2203A, raised
L1:     halt

.program one_of_many
.reg r0 json
.reg r1 json
.reg r2 int
.const k0 json'{"tags": ["a", "b"]}'
.items c0 '$.tags[*]'
        load r0, k0
        load r2, 0
        json_path c0, r0, L1
L1:     json_one r1, c0, many
        halt
many:   emit r1..r2              ; NULL, 0
        json_one r1, c0, L2      ; 22034, raised
L2:     halt

.program wrap
.reg r0 json
.reg r1 json
.const k0 json'{"tags": ["a", "b"], "one": [7]}'
.items c0 '$.tags[*]'
.items c1 '$.one[*]'
.items c2 '$.none[*]'
        load r0, k0
        json_path c0, r0, L1
L1:     json_wrap r1, c0, 0
        emit r1..r1              ; ["a", "b"]
        json_wrap r1, c0, 1
        emit r1..r1              ; the same: more than one item
        json_path c1, r0, L2
L2:     json_wrap r1, c1, 0
        emit r1..r1              ; [7]
        json_wrap r1, c1, 1
        emit r1..r1              ; 7: one item, not wrapped
        json_path c2, r0, L3
L3:     json_wrap r1, c2, 0
        emit r1..r1              ; []
        halt

; Filters, `last`, and lax mode opening an array for a member.
.program filters
.reg r0 json
.reg r1 json
.reg r2 text
.const k0 json'{"links": [{"kind": "github", "url": "g/k"}, {"kind": "blog", "url": "b/k"}, {"kind": "github", "url": "g/k2"}]}'
.items c0 '$.links ? (@.kind == "github").url'
.items c1 '$.links[last].url'
.items c2 '$.links.kind'
        load r0, k0
        json_path c0, r0, L1
L1:     json_wrap r1, c0, 0
        emit r1..r1
        json_path c1, r0, L2
L2:     json_wrap r1, c1, 0
        emit r1..r1
        json_path c2, r0, L3
L3:     json_wrap r1, c2, 0
        emit r1..r1
        halt

; A document is stored and compared as its encoding: keys sorted,
; one encoding per document, so equal documents have equal bytes.
.program casts
.reg r0 text
.reg r1 json
.reg r2 bytes
.reg r3 json
.reg r4 bool
.reg r5 int
        load r0, '{"b": [1, 2.50, -0.0], "a": "xé", "b": true}'
        cast r1, r0
        cast r0, r1
        emit r0..r0
        cast r2, r1
        length r5, r2
        emit r2..r2
        emit r5..r5
        load r3, json'{"b":true,"a":"xé"}'
        eq r4, r1, r3
        emit r4..r4
        cast r3, r2
        eq r4, r1, r3
        emit r4..r4

.program bad_text
.reg r0 text
.reg r1 json
        load r0, '{"a": 1,}'
        cast r1, r0              ; 22P02

.program bad_bytes
.reg r0 bytes
.reg r1 json
        load r0, x'0702'
        cast r1, r0              ; 22P03

; What the verifier refuses.
.program items_key
.reg r0 json
.reg r1 bytes
.items c0 '$'
        load r0, json'1'
        json_path c0, r0, L1
L1:     first c0, done
        key r1, c0               ; an item has no key: 42809
done:   halt

.program items_not_filled
.reg r0 json
.items c0 '$'
        first c0, done           ; not filled yet: 24000
done:   halt

.program path_on_hash
.reg r0 json
.hash c0
        json_path c0, r0, L1     ; 42809
L1:     halt

.program scalar_into_bytes
.reg r0 json
.reg r1 bytes
        json_scalar r1, r0, L1   ; 42804
L1:     halt

.program path_of_text
.reg r0 text
.items c0 '$'
        json_path c0, r0, L1     ; 42804
L1:     halt
