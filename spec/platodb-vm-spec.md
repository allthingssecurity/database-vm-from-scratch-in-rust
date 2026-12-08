# The platodb Virtual Machine Specification

Appendix A of *A Database Virtual Machine from Scratch in Rust*. Working draft: sections marked TODO are not
written yet; the finished specification comes with the book's free update.

This document is normative for platodb: the native library, the CLI, the server and the browser build implement it,
and the conformance suite (chapter 15 of this spec) checks it. Its structure follows *The Java Virtual Machine
Specification* (JVMS): data types, the storage format (the class file's counterpart), the program format, the
instruction set, verification, execution, and the interface to the host.

Conventions:
- `TODO(chNN)` marks a section not written yet; chapter NN of the book is where the rule is introduced.
- Rules use MUST / MUST NOT / MAY (RFC 2119 sense). Every MUST has at least one conformance case, cited as
  `[conf: path/to/case]`.
- Byte layouts as plain-text tables, offsets in decimal, at most 72 characters wide.
- Numbers about speed never appear here; this spec says what happens, not how fast.

---

## 1. Introduction

### 1.1 What the platodb virtual machine is
TODO(ch01, ch09): a machine that runs verified programs over one transactional ordered key-value store; front ends
(SQL with SQL/PGQ and SQL/JSON, the KV API, plugins) compile to its bytecode; the user never writes bytecode.

### 1.2 The three promises
TODO(ch01): one bytecode; one value and file format; one semantics. Same file, same program, same result on every
platform (native Linux, macOS, Windows; WebAssembly in browsers and under WASI).

### 1.3 Relation to other specifications
TODO: JVMS (structure), SQLite file format (precedent for the file), ISO/IEC 9075 (SQL, Part 16 SQL/PGQ), SQL/JSON
path language, WebAssembly core spec (the JIT target).

### 1.4 Notation
(Chapter 9.) `u8` is one byte; `u16le`, `u32le` and `u64le` are unsigned integers of 2, 4 and 8 bytes, least
significant byte first; `u64be` is most significant first. `varint` is unsigned LEB128 (3.1). Byte strings are
written in hex (`00 70 62 63`). `a..b` is a range including both ends when it names registers (`r1..r3` is r1, r2
and r3) and excluding `b` when it names bytes (`0..60`). Examples of programs are platodb assembly (chapter 7), in
`code` font, one instruction per line.

---

## 2. The structure of the platodb virtual machine

### 2.1 Data types
(Chapter 3.) A value has exactly one of the types below. Every type has a place in the one value order (3.2.1),
so any two values compare, whatever their types.

- 2.1.1 `null`: one value, NULL. In the value order NULL is lower than every other value.
- 2.1.2 `bool`: `false` and `true`; `false` is lower.
- 2.1.3 `int`: a 64-bit two's complement integer, -2^63 to 2^63-1.
- 2.1.4 `float`: an IEEE 754 binary64 number. Every NaN an implementation stores, in a key or a row, MUST be the
  canonical NaN `0x7FF8000000000000` (positive, quiet, no payload), whatever produced it; native and WebAssembly
  arithmetic may produce NaNs with other signs and payloads. In the value order `-0.0` equals `0.0`, and NaN equals
  NaN and is higher than `+inf` (PostgreSQL's rule). A row (3.1) keeps the sign of a zero; a key (3.2.3) does not.
  (Chapter 10.) A register, too, holds only the canonical NaN (11.5.2). `[conf: format/keys.txt]`
  `[conf: format/rows.txt]` `[conf: conformance/vm/floats.pasm]`
- 2.1.5 `text`: a sequence of Unicode scalar values, stored as UTF-8. Decoders MUST reject bytes that are not
  UTF-8. Text compares by its UTF-8 bytes, which is code point order.
- 2.1.6 `bytes`: any sequence of bytes; compares by memcmp.
- 2.1.7 `timestamp`: an `int` count of microseconds since 1970-01-01T00:00:00Z, without a time zone.
- 2.1.8 `json` (chapter 16): a document, one JSON value (RFC 8259): `null`, `true`, `false`, a number, a string,
  an array of values or an object, a set of (string, value) entries with distinct strings. It is held as its
  encoding of 3.3, and two documents are equal exactly when their encodings are. In the value order a document is
  higher than every value of another type, and two documents compare by their encodings' bytes, an order that means
  nothing but equality. Arrays and objects are not types of their own: they exist inside a `json` value. A JSON
  number with no fraction and no exponent that fits in 64 bits is an int inside the document, any other a float;
  JSON has no NaN and no infinity. `[conf: format/rows.txt]` `[conf: conformance/vm/json.pasm]`
- 2.1.9 Internal types the verifier tracks but values never take: `cursor`, `key`, `row`, `program counter`
- 2.1.10 There is no `decimal` type in the core (decision of 2026-12-02). Key tags 0x40 to 0x4F are reserved for
  types later chapters add (3.2.1); chapter 16 takes 0x40 for `json`.

### 2.2 Registers
(Chapter 9.) A program declares its registers, `r0` to `r(n-1)`, each with one type of 2.1 other than `null`:
`bool`, `int`, `float`, `text`, `bytes` or `timestamp` (6.3), and (chapter 16) `json`. Every register may also hold NULL. Each run of a
program has its own registers; before the first instruction every register holds NULL, except the parameter
registers, which hold the run's arguments in register order. An argument or a result whose type is not the
register's type MUST NOT be stored: the instruction fails with 42804 (`r3 is int, the value is text`). Keys and
rows live in `bytes` registers as their encodings (3.1, 3.2). `[conf: conformance/vm/types.pasm]` (Chapter 11.)
The verifier proves the rule before a program runs for every value an instruction computes (10.3); only values the
data decides, the arguments and what `column` and `key_column` read, are still checked as they are stored.

### 2.3 Cursors
(Chapter 9.) A cursor is a position in the key order of one keyspace (2.4), inside the transaction that opened
it, and it reads that transaction's snapshot (12.2). A program declares its cursors, `c0` to `c(n-1)`, each with a
keyspace and a mode, `read` or `write` (6.4). A cursor is in one of three states:

- **closed**: before `open`, after `close`, and in every transaction it was not opened in;
- **on a key**: after a positioning instruction (`first`, `last`, `seek_*`, `next`, `prev`) found a key;
- **on no key**: opened and not yet positioned, or a positioning instruction found no key.

`key` and `value` read the key the cursor is on, and `next` and `prev` move from it; on a closed cursor they fail
with 24000 (`cursor c0 is not open`), on a cursor on no key with 24000 (`cursor c0 is not positioned on a key`).
When a transaction ends (`commit`, `rollback`, `halt`), every cursor is closed. A write through any cursor of the
transaction is seen by every cursor of the same keyspace. (Chapter 11.) A cursor whose key was deleted stays on the
**hole** the key left: it still counts as on a key, `key` gives the deleted key, `value` gives NULL, and `next`
(`prev`) moves to the first key after (before) it. A `put` of the same key fills the hole again.
`[conf: conformance/vm/verify.pasm]` (`deleted_key`). A `write` cursor can be opened only in a write transaction
(25006). (Chapter 12.) When a transaction begins (`begin`), each cursor's keyspace is looked up by name in the
catalog as the transaction's snapshot holds it (5.1); `open` of a cursor whose keyspace does not exist fails with
42P01 (`keyspace "orders" does not exist`). A cursor on `kv` or `catalog` while the file has no such tree is open on
no keys. `[conf: conformance/vm/cursors.pasm]` `[conf: kv/programs.kv]`

#### 2.3.1 Sorters
(Chapter 14.) A **sorter** is a cursor on no keyspace: a run puts pairs of `bytes` (a key and a value) into it in
any order and reads them back in key order (3.2), pairs with equal keys in the order they were put (the sort is
stable). It is declared `.sorter cN` (7.2; mode 2 in 6.4, with an empty name) and is empty when opened. `open`
needs a transaction, of either kind (25P01), and `put c, k, v` adds a pair in a read transaction too: a sorter
writes nothing to the database. The first `first c, L` sorts and stands on the smallest pair (or jumps to L if
there are none); `next`, `key` and `value` then work as on a keyspace, and a later `first` reads again from the
start. A `put` after the first `first` fails with 55000 (`a sorter takes no pairs once it has been read`). `last`,
`prev`, `seek_*`, `insert`, `delete` and `index_seek` are not a sorter's: the verifier rejects them with 42809
(`c1 is a sorter, and seek_ge is not a sorter's`), and so does a run without it. A sorter lives no longer than its
transaction: `close`, `commit`, `rollback`, `halt` and an error drop its pairs. How much of a sorter is kept in
memory, and what happens beyond that, is 11.10. `[conf: conformance/vm/sorter.pasm]` (Chapter 23.) A **top-N
sorter**, declared `.sorter cN top N` (the keyspace name `top N`, N from 0 to 10,000 in decimal without leading
zeros; any other name the loader rejects, 6.4), keeps only the first N pairs in key order, pairs with equal keys in the order they were put:
exactly the first N pairs a sorter would give back. It holds them in a heap of at most N pairs, so it never spills;
a `put` whose pair would come after the N kept ones drops it, and a kept pair pushed out by a new one is dropped
then. Everything else is a sorter's. A run's counts include the pairs dropped (`Stats.sort_dropped`, printed as
"pairs dropped by a top-N sorter"). `[conf: conformance/vm/group.pasm]` `[conf: sql/groups.sql]`

#### 2.3.2 Hash tables
(Chapter 15.) A **hash table** is a cursor on no keyspace that finds pairs by equal key: the build side of a hash
join. It is declared `.hash cN` (7.2; mode 3 in 6.4, with an empty name) and is empty when opened; `open` needs a
transaction of either kind (25P01). `put c, k, v` adds a pair, keys repeating freely. `seek_eq c, k, L` stands on
the first pair whose key has the same bytes as k, or jumps to L; `next c, L` stands on the next pair with that same
key and jumps to L if there is one, so pairs with one key come back in the order they were put. `key` and `value`
read the pair it stands on. The first `seek_eq` ends the building: a `put` after it fails with 55000 (`a hash table
takes no pairs once it has been probed`). A hash table that outgrows its memory splits its pairs into
**batches** (11.10) and holds one batch at a time; a `seek_eq` whose key belongs to another batch finds nothing.
`next_batch c, L` (8.2.11) puts the next batch in memory and jumps to L, or, after the last batch, puts batch 0
back and goes on, so the program runs its probe side once per batch and can go round again. With one batch,
`next_batch` always goes on. `first`, `last`, `prev`, `seek_ge`, `seek_le`, `insert`, `delete` and `index_seek` are
not a hash table's (42809, `c2 is a hash table, and first is not a hash table's`), and `next_batch` is only a hash
table's (42809, `c1 is a sorter, and next_batch is not a sorter's`). A hash table lives no longer than its
transaction, as a sorter does. `[conf: conformance/vm/hash.pasm]`

#### 2.3.3 Item cursors
(Chapter 16.) An **item cursor** holds the items a SQL/JSON path (13.4.4) selects from one document, in the order
the path selects them. It is declared `.items cN 'PATH'` (7.2; mode 4 in 6.4, the path's text in place of a
keyspace name); the path is parsed when the program is loaded, and a path that does not parse is refused there
(42601, or 54001 over the limits of 3.5). `json_path c, r, L` (8.2.12) fills it from the document in r and leaves
it on no item; `first`, `next` and `value` then read the items as on a sorter, `value` giving each item as a
`json` value (an item is always a whole JSON value: a scalar, an array or an object). It needs no `open` and no
transaction, and it writes nothing. `json_one` and `json_wrap` read all its items at once. `open`, `put`, `insert`,
`delete`, `seek_*`, `last`, `prev`, `key`, `index_seek` and `next_batch` are not an item cursor's (42809, `c0 is an
item cursor, and key is not an item cursor's`), and `json_path`, `json_one` and `json_wrap` are only an item
cursor's (42809, `c0 is not an item cursor, and json_path is an item cursor's`). Reading one before a `json_path`
filled it fails with 24000 (`cursor c0 is not open`), found by the verifier as for any cursor not open (10.4).
`[conf: conformance/vm/json.pasm]`

#### 2.3.4 Column cursors
(Chapter 19.) A **column cursor** reads a table's column copy (5.7) one **group** of rows at a time. It is
declared `.cursor cN NAME columns` (7.2; mode 5 in 6.4), NAME the copy's keyspace (`posts_columns`), and is
resolved at `begin` like a keyspace cursor (2.3). `open` on a keyspace that is not a column copy fails with 42809
(`keyspace "catalog" is not a column copy`); a `write` cursor on a copy fails the same way at its `open`, since only
the copy's table writes it (5.7). `first c, L` stands on the first group (or jumps to L if the copy is empty), `next
c, L` on the next one, as on a keyspace, so a group loop is a cursor loop for the verifier (10.6). On a group, the
cursor holds a **selection**: at first every row of the group, narrowed by `sel_*` and read by `sel_count` and the
`col_*` folds (8.2.15). `row_first` and `row_next` stand on the selected rows one at a time, in key order, and
`col` reads a column of the row it stands on. A column's chunk (3.4) is read the first time an instruction of the
group asks for it, so a column no instruction names is never read. `key`, `value`, `last`, `prev`, `seek_*`,
`put`, `insert`, `delete`, `index_seek`, `expand`, `next_batch` and `json_*` are not a column cursor's (42809, `c0
is a column cursor, and key is not a column cursor's`), and the column instructions are only a column cursor's
(42809, `c1 is not a column cursor, and sel_count is a column cursor's`), except `col_put` and `col_delete`, which
take a `write` cursor on a copy (8.2.15). `[conf: conformance/vm/columns.pasm]` `[conf: sql/columns.sql]`

#### 2.3.5 Group tables
(Chapter 23.) A **group table** is a cursor on no keyspace that keeps, for each **group** (a distinct key of
`bytes`), the values of a few registers, its **run**: the group's own values and its running aggregates. It is
declared `.group cN rA rB ...` (7.2; mode 6 in 6.4, the registers' names in place of a keyspace name: at least one,
each at most once, each declared; else the loader rejects the program, 6.4) and is empty when opened; `open` needs a transaction of either kind
(25P01). The run's registers always hold the **current** group's values. `group c, k, L` (8.2.11) makes the group
of key k current: it saves the run's registers into the group that was current, if any; then, if a group with
the bytes of k exists, it loads that group's values into the run's registers and jumps to L; if not, it makes a
new group and leaves the registers as they were, for the program to set (a new group's first row gives its
values). `first c, L` stands on the group of the smallest key, loading its values (or jumps to L if there are no
groups), and `next c, L` on the next one, so the groups come back in key order (3.2) whatever the order of the
table's own index (11.9); `key r, c` gives the current group's key. A `group` after the first `first` fails with
55000 (`a group table takes no rows once it has been read`). `value`, `put`, `last`, `prev`, `seek_*`, `insert`,
`delete`, `index_seek`, `next_batch`, `expand`, `json_*` and the column instructions are not a group table's
(42809, `c0 is a group table, and value is not a group table's`), and `group` is only a group table's (42809, `c0
is not a group table, and group is a group table's`). A group table keeps every group in memory: unlike a sorter
or a hash table it does not spill (11.10), and the SQL planner uses one only when the groups it expects fit in
query memory (13.4.2). A run's counts include the rows put into groups (`Stats.grouped`), the hash table lookups
(`Stats.group_probes`: a row whose key is the current group's needs none) and the groups made
(`Stats.groups_made`), printed as "591500 rows into 4 groups (214014 lookups)". A group table lives no longer
than its transaction. `[conf: conformance/vm/group.pasm]` `[conf: sql/groups.sql]`

### 2.4 Keyspaces
(Chapter 5.) Each keyspace is stored as its own B+tree (4.4), named by its root page; the user sees one ordered
space of keys. (Chapter 12.) A keyspace has a **name**: 1 to 64 bytes of `a`-`z`, `0`-`9` and `_`, starting with a
letter, one case only. Two keyspaces are built in: `kv`, chapter 5's tree, whose root the file header names (4.2,
offset 56), and `catalog`, the catalog itself (5.1). Every other keyspace is made by the host (13.3) and listed in
the catalog with its root page and its **schema**: the types of its key's parts and of its value's columns. A
program names keyspaces in its cursor declarations (6.4) and never sees a root page. `[conf: kv/keyspaces.kv]`

### 2.5 Transactions and snapshots
(Chapter 7.) Every read and write of the store happens inside a transaction. Any number of connections, in one
process or in many, may read a database at once; at most one may write. A reading transaction sees a **snapshot**:
the database as the last commit before its first read left it, unchanged for its whole life, whatever other
connections commit meanwhile. The writing transaction sees its own changes. A program therefore sees one consistent
state of the database from its first instruction to its last (12.2, 12.3).

### 2.6 Program activations and calls
(Chapter 11.) A run is one **activation** of one program: its own registers, cursors and transaction, started by
the host with the arguments for its parameter registers. The host may start a program it was given or a stored
program by name (5.8); either way the program is verified first (10.1). Format 1 has no instruction that calls
another program, so there is no call depth to limit. (Chapter 13.) The SQL front end of chapter 13 compiles each
statement to one program and needs no calls. (Chapter 15.) Joins too are one program, its loops nested or its
hash tables built before the probe loop (13.4.3). (Chapter 18.) Several requests run as one transaction are one
program as well: the linker (13.4.7) places each request's code after the one before it, so there is still no call.
(Chapter 25.) A plugin's front end (13.8) compiles each request to one program as well. `call` and `return` between
programs, with a depth limit and fuel shared by the whole call tree, are not in this edition: no front end of the book
needs them.

### 2.7 Output: rows and results
(Chapter 9.) `emit rA..rB` hands the values of the registers `rA` to `rB` to the caller as one row, in order. A
run's result is the sequence of rows it emitted, plus two counts: the rows emitted and the **changes** (keys put,
inserted, or deleted that existed). A row is emitted at once; if the program fails later, its rows have already
been seen, but its writes are undone (11.1). (Chapter 13.) A program may declare its **results**: a name and a
type for each column of the rows it emits (6.6). Then every `emit` gives exactly those columns, of those types or
NULL (10.3), and the host can tell a caller what a statement returns before running it. A run stops at each
`emit` and hands the row to the host, which resumes it for the next row (13.3); nothing is buffered.

### 2.8 Errors
(Chapter 10.) An error a program can see has three parts: a **SQLSTATE**, the five-character code of the SQL
standard (PostgreSQL's code for the same condition where it has one); a message (PostgreSQL's text where it has
one); and the index and text of the instruction that raised it:

```
error 22012: instruction 2 (div r0, r0, r1): division by zero
```

An error is part of a run's result, as its rows are: the same program on the same inputs (11.9) MUST raise the same
error, with the same code and message, at the same instruction, on every implementation. The run stops at that
instruction and its open transaction is rolled back (11.8). Errors before the first instruction (a wrong number of
arguments) have no instruction and may have no code. A failure of the implementation itself (a bug, an exhausted
machine) is not an error in this sense and has no SQLSTATE. Appendix A.1 lists the codes.

---

## 3. Values and their encodings

### 3.1 Value encoding (rows and stored values)
(Chapter 3.) A row is a list of values stored as the value part of a key-value pair. Rows are never compared as
bytes. Layout:

```
row   = count:varint  type:u8 * count  body * count
type  = 0 null | 1 false | 2 true | 3 int | 4 float | 5 text | 6 bytes
        | 7 timestamp | 8 json
body  = null, false, true: no bytes
        int, timestamp:    zigzag varint ((v << 1) ^ (v >> 63))
        float:             u64le, the IEEE 754 bits
        text, bytes:       length:varint, then the bytes
        json:              length:varint, then the encoding (3.3)
```

`varint` is unsigned LEB128 (WebAssembly's): seven bits per byte, lowest group first, high bit set on every byte
but the last, at most ten bytes. A decoder MUST reject a varint with a redundant final 0x00 byte or a value above
2^64-1, a type byte above 8, text that is not UTF-8, a document whose encoding breaks a rule of 3.3, a NaN that is not canonical, a count above the limit of 3.5,
and bytes after the last body. A float body keeps the sign of zero. `[conf: format/rows.txt]`

### 3.2 Order-preserving key encoding
(Chapter 3.) A key is a tuple of values (components), each with a direction, ascending or descending. The
encoding MUST satisfy, for any two tuples `a` and `b` of the same keyspace: `memcmp(enc(a), enc(b))` has the sign
of the value comparison of `a` and `b` (3.2.6), and `enc(a) = enc(b)` exactly when `a` and `b` are equal. Every
byte string in this section is given in hex. All vectors: `[conf: format/keys.txt]`.

#### 3.2.1 Type tags and their order
Every component starts with a tag byte. Ascending tags:

```
tag        type       body
0x01       null       none
0x02       false      none
0x03       true       none
0x0C-0x1C  int        0 to 8 bytes (3.2.2)
0x21       float      8 bytes (3.2.3)
0x30       text       escaped, terminated (3.2.4)
0x31       bytes      escaped, terminated (3.2.4)
0x32       timestamp  8 bytes: u64be of (v XOR 2^63)
0x40       json       the encoding (3.3), escaped as bytes (3.2.4)
0x41-0x4F  reserved for later types
```

So values of different types order by tag: NULL, bool, int, float, text, bytes, timestamp, json. An `int` and a `float`
never compare by number in a key: every int is lower than every float. Tags 0x00, 0x04 to 0x0B, 0x1D to 0x20, 0x22
to 0x2F, 0x33 to 0x3F and 0x41 to 0xFF are not ascending tags; a decoder MUST reject a component that starts with
one, except the inverted tags of 3.2.5.

#### 3.2.2 Integers
Zero is the tag 0x14 alone. A positive integer that needs `n` bytes (1 to 8) is the tag `0x14 + n` followed by its
`n` bytes big-endian without leading zero bytes. A negative integer whose magnitude needs `n` bytes is the tag
`0x14 - n` followed by the one's complement of the magnitude's `n` bytes. Examples: 1 is `15 01`, -1 is `13 fe`,
-5551212 is `11 ab 4b 93` (FoundationDB's tuple layer vector), -2^63 is `0c 7f ff ff ff ff ff ff ff`. A decoder
MUST reject a body with a leading zero magnitude byte or a magnitude outside the int range.

#### 3.2.3 Floats
Before encoding, `-0.0` becomes `0.0` and every NaN becomes the canonical NaN (2.1.4). Then, with `b` the IEEE 754
bits as a u64: if the sign bit is set, `t = NOT b`, else `t = b XOR 2^63`. The body is `t` as u64be. Result order:
`-inf`, negative numbers, zero, positive numbers, `+inf`, NaN. A decoder MUST reject the encodings of `-0.0` and of
any NaN but the canonical one. The key therefore loses the sign of zero; a row keeps it (3.1).

#### 3.2.4 Text and bytes
The body is the bytes with every 0x00 written as `00 ff`, then the terminator `00 01`. A 0x00 in a body MUST be
followed by 0xFF or 0x01; anything else is an error. No encoded string is a prefix of another, which is what 3.2.5
needs. Text is encoded as its UTF-8 bytes; text under the NOCASE collation is encoded after ASCII case folding
**down** ('A' to 'Z' become 'a' to 'z'; nothing else changes), so a key holds the folded text and the row holds the
original. Under NOCASE, `'_'` (0x5F) sorts before letters, as in SQLite.

#### 3.2.5 Descending components
A descending component is the ascending encoding of the value with every byte inverted (XOR 0xFF), tag included.
Inverted tags are 0xB0 and above, so a decoder knows the direction of every component from its first byte. With
3.2.1, NULL is the lowest value in both directions, so it comes first in an ascending component and last in a
descending one (SQLite's order; PostgreSQL's default is the opposite).

#### 3.2.6 Composite keys and prefixes
A key is the concatenation of its components' encodings. Tuples compare component by component, each component in
its direction; when one tuple is a prefix of the other, the shorter is lower. Because every component encoding is
prefix-free, the bytes of a tuple's prefix are a prefix of the tuple's bytes, and a range scan over all keys that
start with given components is a scan over a byte prefix.

#### 3.2.7 Why keys are big-endian while page structures are little-endian
memcmp compares the first byte first, so for numbers to compare correctly as bytes their most significant byte
must come first: keys are big-endian. Nothing compares page structures (3.1, 4.2 to 4.6) as bytes; they are read
as numbers, and every CPU platodb targets (x86-64, arm64, wasm32) is little-endian, so they are little-endian.

### 3.3 Document encoding
(Chapter 16.) A `json` value (2.1.8) is stored, in a row (3.1) or a key (3.2), and computed, in a register, as one
byte string:

```
value  = tag:u8 body
tag    = 0 null | 1 false | 2 true | 3 int | 4 float | 5 string
         | 6 array | 7 object
int    = zigzag varint (3.1)
float  = u64le, the IEEE 754 bits; finite, never -0.0
string = length:varint, UTF-8 bytes
array  = count:varint, end:u32le * count, element * count
object = count:varint, end:u32le * count, (key value) * count
key    = length:varint, UTF-8 bytes
```

`end[i]` is where element (or entry) i ends, counted from the first element's first byte, so element i is the
bytes from `end[i-1]` (0 for i = 0) to `end[i]`: a reader finds element i, or the value of a key, without reading
the others. An object's keys are strictly ascending by their bytes, so a key is found by binary search. Each
document has exactly one encoding: keys sorted, a key that the JSON text repeats kept once with its last value
(PostgreSQL's `jsonb` does the same), numbers as 2.1.8 says. A decoder MUST reject: an unknown tag; a varint that
3.1 rejects; a float that is NaN, infinite or -0.0; a string that is not UTF-8; a count larger than the bytes left
could hold (each element takes at least 5 bytes with its offset); an `end` that is not where its element ends;
keys out of order or repeated; nesting deeper than 3.5 allows; bytes after the value. A `json` value read from a
row, a key or a `cast` from `bytes` is checked against every rule before any instruction sees it.

JSON text is read by RFC 8259's grammar (no comments, no trailing commas, no NaN), whitespace allowed between
tokens; an error is 22P02 (`invalid input syntax for type json: unexpected "}" at offset 9`). A document is written
as text with `", "` between elements, `": "` after keys, keys in the encoding's order; in strings only `"`, `\` and
control characters are escaped (`\n`, `\r`, `\t`, `\b`, `\f`, else `\u00XX`); an int in decimal, a float in the
shortest form that reads back to the same bits, with `.0` after a whole number (`100.0`, `2.5`, `1e300`). `[conf: format/rows.txt]` `[conf: format/keys.txt]`
`[conf: conformance/vm/json.pasm]` `[conf: sql/json.sql]`

### 3.4 Column chunk encodings
(Chapter 19.) A **chunk** holds the values of one column for a group of rows (5.7), NULLs included, in row order.
Its bytes are an encoding number, the row count and the NULL count, a **validity bitmap** if there are NULLs, and
a body for the values that are not NULL (n = rows - nulls), in order:

```
chunk  = enc:u8  rows:varint  nulls:varint  [valid]  body
valid  = ceil(rows / 8) bytes, present only if nulls > 0;
         bit i of byte i / 8 (lowest bit first) set when row i has a value
0 plain        len:varint row             the n values as one row (3.1)
1 dictionary   len:varint row  w:u8  codes
               row: the distinct values, in order of first appearance;
               codes: n numbers of w bits, each the place of its value in the row
2 run-length   len:varint row  lengths
               row: one value per run of equal values; lengths: one varint per run
3 frame        tag:u8  base:zigzag  w:u8  n numbers of w bits
  of reference value = base + number; tag 3 (int) or 7 (timestamp), as in 3.1
4 delta        tag:u8  first:zigzag  base:zigzag  w:u8  n - 1 numbers of w bits
               value(0) = first; value(i) = value(i - 1) + base + number(i)
```

Varints and zigzag are 3.1's. **Bit-packing** writes numbers of w bits (0 to 64) one after another, lowest bit
first, in ceil(count x w / 8) bytes, as Parquet's bit-packed runs do; a reader MUST reject bits set after the last
number. Equal values are equal by 3.1's encoding: `0.0` and `-0.0` are two dictionary entries, and every NaN with
the same bits one. Frame of reference and delta apply when every value is an `int` or every value a `timestamp`;
their arithmetic wraps at 64 bits, so any two values fit. A writer computes every encoding that applies and keeps the
**smallest**, the lower number on a tie, so a chunk's bytes are a function of its values alone and every build
writes the same file; dictionary and run-length keep a value of any type, plain any value at all. A dictionary's
codes are 0 bits wide when it has one entry. A reader MUST check every count, width and length against the bytes
and the limits of 3.5 (a chunk holds at most 4,096 rows) and report a chunk that breaks one as damaged (4.11),
never panic. `[conf: sql/columns.sql]` (`platodb-format/src/chunk.rs`, its tests: each encoding wins on some
values, NULLs at every place, and damaged chunks.)

### 3.5 Limits
(Chapter 3; chapter 10 applies them to the values a program makes; chapter 16 adds nesting depth.)

| Limit | Value | Why |
|---|---|---|
| encoded key | 512 bytes | at least four keys in an interior page (chapter 5); `make_key` fails with 54000 beyond it |
| stored value | 1,000,000,000 bytes | SQLite's default `SQLITE_MAX_LENGTH` (chapter 5); `make_row` fails with 54000 beyond it |
| columns in a row | 4,096 | a row header stays small |
| varint | 10 bytes, at most 2^64-1 | LEB128 of a u64 |
| document nesting | 100 arrays and objects deep | the recursive readers stay inside WebAssembly's stack; 22P02 or a decode error beyond it (chapter 16) |
| SQL/JSON path | 4,096 bytes of text (42601 beyond); 32 steps, and filters 32 deep (54001 beyond) | a path is parsed once per program (chapter 16) |

---

## 4. The database file format

### 4.1 Files
(Chapter 3; chapter 6 adds the WAL.) A database is one file of whole pages plus a write-ahead log beside it, named
by appending `-wal` to the database file's name (`social.db-wal`). Page 0 holds the file header (4.2); pages 1 and
up hold the structures of 4.4 to 4.6. The current content of page N is its newest committed frame in the WAL
(4.8.4), or, if the WAL holds none, the database file's page N. After a checkpoint that empties the WAL (4.9), the
database file's length MUST equal the header's page count times the page size. The same bytes, of both files, are
valid on every platform.

### 4.2 The file header
(Chapter 3.) Page 0 holds the header in its first 64 bytes; the rest of page 0 is zero. All numbers little-endian.

```
offset size field
     0   16 magic            "platodb format 1" (ASCII, no terminator)
    16    4 page size        4096
    20    2 read version     1
    22    2 write version    1
    24    4 change counter   raised by every commit that logs page 0
                             (chapter 6; the WAL, not this field,
                             tells readers of changes)
    28    4 page count       pages in the file, page 0 included
    32    4 free list head   first trunk page of the free list, or 0
    36    4 free pages       number of pages on the free list
    40    4 catalog root     root page of the catalog, or 0
                             (chapter 11: stored programs, 5.8;
                             chapter 12: keyspaces, 5.1)
    44    4 application id   set by the application
    48    4 user version     set by the application
    52    4 writer version   major*1000000 + minor*1000 + patch of the
                             platodb that last wrote the file
    56    4 kv root          root page of the keyspace `kv`, or 0
                             (chapter 5; 5.1)
    60    4 crc32c           of bytes 0..60 and 64..4096, then the page
                             number 0 as u32le
```

A reader MUST check, in this order: the magic (else "not a platodb database file"), the CRC32C (4.3), the read
version (4.13), the page size. `[conf: platodb-cli/tests/format.rs]` (a new file's header, byte for byte, and a
flipped bit rejected.)

### 4.3 Pages
(Chapter 3.) Every page is 4096 bytes. Pages are numbered from 0 by their offset (`number * 4096`). Every page but
page 0 starts with this header (little-endian):

```
offset size field
     0    4 crc32c      CRC32C of bytes 4..4096, then the page number
                        as u32le
     4    1 page type   1 leaf, 2 interior, 3 overflow, 4 free-list
                        trunk; any other value is an error
     5    1 reserved    0
     6    2 cells       number of cells on the page
     8    2 content     offset of the first byte of the cell content
                        area (4096 when the area is empty)
    10    2 holes       free bytes inside the cell content area
    12    4 link        interior: right-most child; overflow and
                        free-list trunk: next page; leaf: 0
```

A reader MUST verify the CRC32C of every page it reads from the file and report a mismatch with the page number;
it MUST check that `16 + 2 * cells <= content <= 4096` and `holes <= 4096 - content`. Mixing the page number into
the checksum makes a correct page stored at the wrong offset fail. CRC32C is the Castagnoli CRC of RFC 3720
(polynomial 0x1EDC6F41, reflected, initial value and final XOR 0xFFFFFFFF; the CRC of the ASCII string
"123456789" is 0xE3069283). What the rest of each page type holds is in 4.4 (leaf, interior), 4.5 (overflow) and
4.6 (free-list trunk).

### 4.4 B+tree pages
(Chapter 5.) A keyspace is stored as one B+tree: keys and values in the leaves, separator keys and child page
numbers in the interior pages. Keys are byte strings of at most 512 bytes (3.5), compared with memcmp (a shorter
key that is a prefix of a longer one is lower); keys are unique within a tree. A tree is named by its **root
page**, which MUST NOT change for the life of the tree. The file header's `kv root` (4.2) names the one tree the
`kv` commands use; chapter 12's catalog names the others.

#### 4.4.1 The slotted page
After the 16-byte page header (4.3) comes the **slot array**: `cells` u16le offsets, one per cell, in key order.
Cells are stored in the **cell content area**, from `content` to the end of the page, in any order. Between the
slot array and `content` is free space. Inside the content area, bytes that belong to no cell are **holes**; the
header's `holes` field counts them. A page MUST satisfy: every slot points into the content area; no two cells
overlap; the cells' lengths plus `holes` equal `4096 - content`. An implementation MAY compact a page (move the
cells together and set `holes` to 0) at any time.

```
offset          contents
     0..16      page header: type 1 (leaf) or 2 (interior)
    16..16+2n   slot array: u16le offset of cell 0 .. cell n-1
       ..content  free
 content..4096  cells and holes
```

`[conf: conformance/store/leaf.txt]` (a leaf page's bytes after three puts.)

#### 4.4.2 Leaf pages
Page type 1; `link` is 0. Each cell is one key and its value:

```
leaf cell = key_len:varint  value_len:varint  key  local_value
            [first_overflow:u32le]
```

`local_value` is the first `L` bytes of the value, where `L` follows from `key_len` and `value_len` alone (4.5);
when `L < value_len`, the cell ends with the number of the first overflow page. A leaf cell is at most 1,018 bytes
(`(4096 - 16) / 4 - 2`), so four cells and their slots fit in a page. A value is at most 1,000,000,000 bytes.

#### 4.4.3 Interior pages
Page type 2. An interior page with `n` cells has `n + 1` children: the child of each cell, then `link`, the
right-most child.

```
interior cell = child:u32le  key_len:varint  separator
```

With separators `s0 < s1 < ... < s(n-1)`, child `i` holds the keys `k` with `s(i-1) <= k < s(i)` (no lower bound for
child 0, no upper bound for the link). A search for `k` follows child `i`, where `i` is the number of separators
`<= k`. A separator need not be a key in the tree; any byte string between the last key on its left and the first
on its right (`left < s <= right`) is valid. An interior page MAY have no cells (one child, its link); a root with
no cells MAY be replaced by its child's content.

#### 4.4.4 Well-formed trees
Every leaf is at the same depth (the **height** of the tree; a tree whose root is a leaf has height 1). A tree is
at most 20 levels deep; a reader MUST report a deeper tree as damaged rather than follow it. Keys in each page are
strictly increasing, and every key under child `i` lies in the range of 4.4.3. A leaf other than the root holds at
least one cell. Every page of the file other than page 0 is in exactly one place: a tree, an overflow chain, or
the free list. A reader that finds a rule broken MUST return an error naming the page and MUST NOT panic.
`platodb debug check` checks all of 4.4 to 4.6. `[conf: platodb-store/tests/model.rs]`

#### 4.4.5 What writers may choose
How a full page is split (where the cut falls, how long the separator is), whether pages are ever merged, and
when a page is compacted do not change what a reader sees and are not specified. platodb splits at the middle by
bytes, puts only the new cell in the new page when it is appended at the right edge of the tree, shortens
separators to the shortest prefix that works, and frees a page only when it becomes empty (no merging).

### 4.5 Overflow pages
(Chapter 5.) A value that does not fit in a leaf cell continues in a chain of overflow pages. With `F =
varint_len(key_len) + varint_len(value_len) + key_len`:

- if `F + value_len <= 1018`, the whole value is local (`L = value_len`) and there is no chain;
- otherwise let `R = value_len mod 4080`; if `F + R + 4 <= 1018` then `L = R`, else `L = 0`.

The other `value_len - L` bytes are in `ceil((value_len - L) / 4080)` overflow pages, in order. An overflow page has
page type 3, `cells` 0, `content` 4096, `holes` 0 and `link` = the next page of the chain (0 on the last); bytes
16 to 4096 hold 4080 bytes of the value (the last page: what is left, then zeros). The rule makes every page of a
chain full when `L > 0`. `[conf: platodb-store/tests/model.rs]`

### 4.6 The free list
(Chapter 5.) Pages that no tree or chain uses are on the free list. The file header (4.2) holds the first
**trunk** page and the number of free pages (trunks included). A trunk page has page type 4, `content` 4096,
`holes` 0, `link` = the next trunk (0 on the last), and `cells` = N, the number of free page numbers it holds (at
most 1,020); bytes 16 to `16 + 4N` hold them as u32le. The pages a trunk names hold nothing meaningful; a reader
MUST NOT read them and a writer MUST NOT expect their old bytes. A page that is freed goes on the head trunk if it
has room, and otherwise becomes the new head trunk. A page is allocated from the head trunk (its last number, or
the trunk itself when it holds none) before the file grows. The file never shrinks (no vacuum yet).

### 4.7 The lock region
(Chapter 7.) Connections coordinate with byte-range locks (13.1.2) on the database file, at offsets that no data
byte can have: the largest database is 2^32 pages of 4096 bytes (2^44 bytes), and the lock region starts at
`LOCK_BASE` = 2^46. Locks never cover a byte of data, which matters where locks are mandatory (Windows), and the
region needs no page reserved in the file (SQLite reserves its "lock-byte page" at 1 GiB inside the file).

```
offset from LOCK_BASE  bytes  lock       held by
                  0        1  exclusive  the writer, for its whole
                                         transaction (12.5)
                  1        1  shared     a connection scanning the WAL
                                         (opening, starting a
                                         transaction)
                             exclusive  a checkpoint looking for read
                                         marks, or restarting the WAL
             16 + m        1  shared     a reader whose snapshot is the
                                         first m frames of the WAL
```

Byte 1 is the **gate**. A connection MUST hold the gate (shared) while it scans the WAL and takes its read mark,
and a checkpoint MUST hold it (exclusive) while it looks for read marks and while it writes a new WAL header. A
reader MUST hold its mark's byte from its first read until it ends. `[conf: platodb-store/tests/txn.rs]`

### 4.8 The write-ahead log
(Chapter 6.) Every change to a page is written to the WAL first, as a **frame** that holds the whole page. A
writer MUST NOT write a page to the database file except by a checkpoint (4.9), so the database file only ever
holds pages of committed transactions (13.1.1). All numbers little-endian.

#### 4.8.1 The WAL header
The WAL starts with a 32-byte header. A WAL shorter than 32 bytes has no header and holds no frames.

```
offset size field
     0    8 magic            "platowal" (ASCII)
     8    4 version          1
    12    4 page size        4096
    16    4 checkpoint seq   +1 each time the WAL restarts
    20    8 salt             a new value at each restart
    28    4 crc32c           of bytes 0..28
```

A header whose magic, CRC32C, version or page size is wrong is invalid; the WAL then holds no frames. A new salt is
`splitmix64(previous salt)`; the first header of a WAL takes `splitmix64(change counter of the file header)`. The
values only need to differ from the previous generation's; any writer MAY choose others.

#### 4.8.2 Frames and commits
Frame `n` (from 0) starts at byte `32 + n * 4120`: a 24-byte frame header, then the 4096 bytes of the page, sealed
with its own CRC32C (4.3) as it would be in the database file.

```
offset size field
     0    4 page number
     4    4 commit           in the last frame of a transaction: the
                             page count after the commit; else 0
     8    4 frame number     n
    12    8 salt             the WAL header's salt
    20    4 crc32c           of: the previous frame's crc32c as u32le
                             (for frame 0, the header's), bytes 0..20
                             of this frame header, the 4096 page bytes
```

A transaction **commits** when its last frame, the one with a non-zero commit field, is durable: a writer writes the
transaction's frames, the commit frame last, then calls `sync` on the WAL once (12.4), and only then reports the
commit. (Chapter 8.) A writer MAY write zeros past the last frame before it needs the space, so that later frames
overwrite blocks the file system already holds; platodb grows the WAL by 256 frames of zeros at a time (about
1 MiB), written for real, never only reserved. A frame whose 24-byte header is all zeros is **empty**. A writer MAY write a page that the open transaction has already logged over that transaction's own frame;
it MUST then recompute the CRC32C of every later frame of the transaction before it writes the commit frame. The
commit frame is always appended. Page 0 is logged when a transaction changes the file header; the header's page
count MUST equal the commit field of the commit frame. `[conf: conformance/store/wal.txt]` (the bytes of a WAL after
one commit.)

#### 4.8.3 Valid frames
Frame `n` is **valid** if the header is valid, all 4120 bytes of it are in the file, it is not empty (4.8.2), its
salt equals the header's,
its frame number is `n`, its CRC32C matches the chain, every frame before it is valid, and its page passes the page
checks of 4.3 (or, for page 0, of 4.2). Because each CRC32C covers the one before it, a frame is valid only after
the very frames that preceded it when it was written: leftovers of an earlier transaction, from this generation or
an older one, cannot pass for part of a later one. `[conf: platodb-store/tests/crash.rs]`

#### 4.8.4 Reading a page
A reader takes a **mark**: the number of frames up to and including the last valid commit frame when its
transaction begins (12.2). Page N is read from the newest frame for page N before the mark, else from the database
file. The writer of the open transaction reads its own uncommitted frames too. Implementations keep an index from
page number to frames; platodb builds it in memory by scanning the WAL when a database is opened (no shared memory,
so the same code runs in a browser), and brings it up to date at the start of every transaction: if the WAL header
is the one it knows, it scans on from its last commit frame; if the header changed (the WAL started over), it scans
again from frame 0. A connection that finds new commits MUST NOT use pages it cached before them.

### 4.9 Checkpoint
(Chapter 6; chapter 7 adds the oldest-reader rule.) A checkpoint runs between transactions, holding the writer
lock (4.7). It:

1. finds the **limit**: under the gate (exclusive), the smallest read mark any reader holds, or the number of
   committed frames if no reader holds one;
2. writes the page of the newest frame before the limit of every page number into the database file at
   `N * 4096`, and extends the file to the page count of the commit that ends at the limit if it is shorter.
   (Chapter 24.) Each page read from the WAL MUST pass its checks (4.3; the header's for page 0) before it is
   written: a read that returned wrong bytes is XX001 and the checkpoint stops, so the frames, the only good copy,
   are kept. The same holds where a writer recomputes the chain of frames it overwrote (4.8.2);
3. calls `sync` on the database file;
4. if the limit is the end of the committed WAL, and, looked up again under the gate, no reader holds a mark,
   restarts the WAL: a new header with the checkpoint sequence plus 1 and a new salt, written and synced before the
   gate is released.

A checkpoint MUST NOT write to the database file a page from a frame at or after any reader's mark: that reader
reads the page from the file when its snapshot has no frame for it. It MUST NOT restart the WAL while any reader
holds a mark: the new generation's frames overwrite frames that reader may still read. Readers that begin while the
pages are copied take marks at the end of the WAL, past the limit, so the copy itself runs without the gate. A
long reader therefore holds the WAL at its length (SQLite calls this checkpoint starvation).
`[conf: platodb-store/tests/txn.rs]`

Before the first frame of a new generation is written, the new header MUST be written and synced on its own, so
that no frame of the new generation can overwrite an old frame while the old header is the durable one. A WAL whose
header was invalid when it was opened MUST be cut to length 0 before the new header is written. A writer MAY cut
the WAL to its header after a restart (platodb does when it closes). A checkpoint interrupted at any point leaves
the WAL as it was, so replaying it again gives the same pages. platodb checkpoints after a commit that leaves 1,000
or more frames in the WAL, and when a connection that committed is closed, unless another holds the writer lock.

### 4.10 Recovery
(Chapter 6.) Opening a database scans the WAL from frame 0 and stops at the first frame that is not valid (4.8.3).
The frames up to and including the last commit frame among the valid ones are the committed WAL; valid frames after
it belong to a transaction that never committed and are ignored, and the next frame a writer writes goes at the
position after the last commit frame. The header (page 0) is the newest committed frame for page 0, else the
database file's. Recovery writes nothing: its result is a function of the bytes of the two files alone, and a
reader that opens the same files on any platform sees the same pages. A database whose WAL ends inside a frame,
whose last frames fail the chain, that has frames with an older salt, or empty frames, is not damaged; those are
the normal traces of a crash, of a reused WAL or of space written ahead.

(Chapter 8.) What recovery reads may include writes that a failed `sync` of an earlier connection never made
durable: the operating system can keep them readable in its cache although they are not on the disk, and no later
`sync` writes them (13.1.3). Therefore a connection that opened a database MUST, in its first write transaction
and before it writes any frame, make the state it recovered durable again: checkpoint every committed frame (4.9,
steps 1 to 3, which write the pages to the database file again and sync it) and restart the WAL with a new header
that is written and synced, even if the WAL held no frame. If a reader holds a mark, the restart waits for a later
checkpoint; this is the limit of the rule (13.1.3). `[conf: platodb-store/tests/sync.rs]`

### 4.11 Integrity checking
(Chapter 6.) `platodb check FILE` opens the database (recovery, 4.10), reports what the scan
of the WAL found (committed frames, commits, where and why it stopped), then checks every rule of 4.4 to 4.6 on
every page of every tree the header names (the kv tree and, from chapter 11, the catalog) and, from chapter 12, of
every keyspace the catalog names, reading each page as 4.8.4 says. It MUST report a broken rule with the page number
and MUST NOT panic. (Chapter 19.) For each column copy, it checks the rules of 5.7 and compares the copy's rows
with its table's (`column copy posts_columns of posts: ok, 249840 rows in 244 groups`).

### 4.12 Export and import
(Chapter 20.) A database leaves its home as one file. **Export**: close the connection, which checkpoints (4.9) a
database it wrote and cuts the WAL to nothing, then copy the database file's bytes; the WAL is not part of an
export. **Import**: with no connection open, replace the database file's bytes with the imported ones and empty its
WAL, sync both (12.4), then open: the file is then exactly what was imported, and recovery finds no frames. Any
platodb opens an exported file (4.13). Two connections that run the same statements in the same order, each
closing where the other closes, on copies of one file, leave the same bytes in their database files on every build,
native or WebAssembly (11.9); chapter 20 checks this between macOS, Linux and three browsers. (Chapter 21.) Natively,
`platodb export FILE OUT`, the shell's `.export OUT` and the C ABI's `pdb_export(path, out)` (13.3.1) write a
**snapshot**: inside one read transaction (12.2), page 0 as the snapshot's header (4.2) and each page N of 1 up to
the page count as the snapshot sees it (4.8.4), to OUT, which MUST NOT exist. The result is the file that a
checkpoint of that snapshot followed by a copy would leave, byte for byte, and other connections may read and write
meanwhile. `platodb import FILE FROM` and `pdb_import(path, from)` read FROM whole and refuse it, changing nothing,
unless its page 0 passes 4.2's checks (magic, CRC32C, read version, page size) and its length is its page count
times the page size; then they replace FILE's bytes, empty its WAL and sync both and the directory. No connection
may have FILE open during an import. `[conf: platodb/src/files.rs]` (an export equals the checkpointed file; an
import refuses a SQLite file and a file of read version 2).

### 4.13 Format versions and compatibility
(Chapter 3.) The magic, the page size field, the two versions and the offset of the header CRC32C (bytes 0 to 23
and 60 to 63 of page 0) never move, in any future format version. A platodb whose own read version is R and write
version W:

- MUST refuse to open a file whose read version is above R ("file needs read version N").
- MUST open read-only a file whose write version is above W and read version at most R.
- MUST write its own write version and writer version into every file it changes.

A format change that older readers can still read but must not write raises only the write version; any other
change raises the read version. This platodb is R = 1, W = 1. (Chapter 12.) Keyspaces add catalog entries and
trees, not a page format, so they keep R = 1, W = 1: a platodb of chapter 11 reads and writes such a file
correctly (it allocates only from the free list and never touches a tree it does not know), and only its `check`
counts the keyspaces' pages as in no tree.

(Chapter 21.) Every door reports these checks in the same words, because they all go through `Header::decode`: the
CLI and shell (`platodb: future.db: file needs read version 2; this platodb reads version 1`), the C ABI
(`pdb_open` returns PDB_ERROR and `pdb_errmsg(NULL)` the message), the Python binding (`platodb.Error`) and
`import`. A write to a file opened read-only fails with 25006 (`file is read-only for this platodb version`), at
the instruction that begins the write transaction. No platodb yet writes a version above 1; `platodb debug version
FILE READ WRITE` rewrites the two fields and the header's CRC32C of a file whose WAL is empty, to make the files
these rules are about.

---

## 5. Data models as key layouts

### 5.1 The catalog
(Chapter 12; chapter 11 put stored programs in it.) The **catalog** is the B+tree whose root the file header names
at offset 40 (0 while the file has none). It is an ordinary tree of keys (3.2) and rows (3.1), one entry per named
thing in the file, keyed by `(kind, name)` so that one kind's entries sit together in name order:

```
key                          row
('keyspace', NAME)           (root int, key types text,
                              value types text
                              [, table text])            (5.2)
('program', NAME)            (program bytes)            (5.8)
```

The type lists are type names of 2.1 separated by single spaces (`'text'`, `'int timestamp'`); the value's list may
be empty (a keyspace of keys only). The built-in keyspaces `kv` and `catalog` (2.4) have no entry. Making a keyspace
allocates a tree (its root never moves, 4.4) and adds its entry in one write transaction; dropping one gives every
page of its tree to the free list (4.6) and removes its entry in one write transaction. Both are host operations
(13.3), not instructions. Errors: 42P07 (`keyspace "sessions" already exists`, also for `kv` and `catalog`), 42602
(`invalid keyspace name "Sessions": ...`), 42P01 (`keyspace "orders" does not exist`), 42939 (`keyspace "kv" is
built in`, for dropping a built-in one). PostgreSQL uses the same codes for tables (`errcodes.txt`, REL_19_0).

Programs may read the catalog through a cursor on `catalog`, and no program may write it (10.4): a root page in it
must always be the root of a tree, which only the host's operations guarantee. A schema is a promise the front ends
keep (5.4), not one the store enforces: a program written by hand may put any row in a keyspace, and a program that
reads it then fails with 42804 where a column's type differs. `[conf: kv/keyspaces.kv]` `[conf: kv/programs.kv]`

### 5.2 Tables (rows)
(Chapter 13.) A **table** is a keyspace (5.4) whose catalog entry has a fourth column: the table's definition, a
`CREATE TABLE` statement in a canonical form that lists every column with its type name of 2.1 and ends with the
primary key, as in `CREATE TABLE users (id int, name text, city text, joined timestamp, PRIMARY KEY (id))`. The key
is the primary key's columns in their order; the row is the other columns in the order of the definition. A table
with only key columns has the empty row. A reader that does not know tables sees a keyspace, which it is; a reader
that does re-parses the definition for the column names. The SQL front end (13.4) makes tables with `CREATE TABLE`
and compiles statements against their definitions; the key-value front end may read and write them as keyspaces.
(Chapter 13: `CREATE TABLE` without a primary key was refused, 42P16.) (Chapter 22.) A table declared without a
primary key is a **rowid table**: its key is a hidden last column `rowid int`, which `*` and `INSERT` without a
column list do not show and which a query may name. `INSERT` gives each new row the largest `rowid` in the table plus
one, or 1 in an empty table (SQLite's rule for a rowid table without AUTOINCREMENT, so a deleted largest `rowid` is
given again); naming `rowid` in an `INSERT` column list or an `UPDATE`'s `SET` is 428C9, and a column of that name
in its definition is 42701. Its definition is written without a primary key. `ALTER TABLE t ADD PRIMARY KEY (c,
...)` (13.4.9) makes it an ordinary table. (Chapter 14.) A column may
be declared `NOT NULL`, and every primary key column is: a statement that would store NULL in one fails with 23502
(`null value in column "name" of relation "users" violates not-null constraint`, PostgreSQL's words), before it
writes the row. The definition writes `NOT NULL` after the type of a column outside the key (`name text NOT NULL`);
key columns are NOT NULL without saying so. A keyspace still accepts NULL in a key, as in chapter 12: the rule is
the table's, kept by the programs SQL compiles. A table's indexes are 5.3. `[conf: sql/create.sql]`
`[conf: sql/constraints.sql]` `[conf: sql/pgbench.sql]`

### 5.3 Secondary indexes
(Chapter 14.) A **secondary index** is a keyspace (5.4) whose catalog entry's fourth column is its definition, a
`CREATE [UNIQUE] INDEX name ON table (col [DESC], ...)` statement, as in `CREATE INDEX users_city ON users
(city)`; the definition names the table, whose columns it indexes. For an index on columns `c1..cn` of a table with
primary key `k1..km`, each row of the table has one entry:

- key: `(c1, ..., cn, k1, ..., km)`, each `ci` ascending or, for `DESC`, descending (3.2.5), the key columns
  ascending. The key columns make every entry unique even when rows share their indexed values.
- value: a row (3.1) of one `bytes` column, the table's key of the row as it is stored: what `index_seek` (9.2)
  needs to find the row.

The keyspace's schema is the indexed columns' types and the key columns' types, and `(bytes)`. A **unique** index
leaves the key columns out of an entry's key when none of its indexed columns is NULL: the key is `(c1, ..., cn)`,
so two rows with the same values have the same key, and `insert` refuses the second (23505, naming the index). NULL
is not equal to NULL, so an entry with a NULL in an indexed column keeps the key columns, and such rows never
clash (PostgreSQL's default; SQLite's too). This is CockroachDB's layout for unique indexes.

An index holds exactly the entries its table's rows call for, no more and no fewer, at every commit: the SQL front
end's programs (13.4.1) write a row and its entries in one transaction. `CREATE INDEX` makes the keyspace and
writes the entry of every row already in the table in the same transaction (a unique index over rows that clash is
not made: 23505, `could not create unique index "cities_name": key ('Pune') is duplicated`). `DROP INDEX name`
removes it; `DROP TABLE name` removes the table and its indexes. `platodb check` (4.11) checks every index against
its table: the set of entries the rows call for, computed by code that shares no instruction with the programs that
wrote them, must equal the set the index holds. A table and an index share one namespace of names (42P07).
`[conf: sql/index.sql]` `[conf: sql/constraints.sql]`

### 5.4 Key-value spaces
(Chapter 12.) A keyspace with a schema stores, for a key of values k1..kn of the key types, the key `(k1, ..., kn)`
(3.2, all parts ascending) and a row (3.1) of the value's columns. The key-value front end (13.4) offers five
requests, each compiled to one program whose parameters are the request's values in order:

- `get KS k1..kn`: one row of the value's columns if the key is there, none if not; for a keyspace with no value
  columns, the key's parts.
- `put KS k1..kn v1..vm`: stores the row under the key, replacing any value; one change.
- `del KS k1..kn`: removes the key; one change if it was there.
- `scan KS [prefix k1..kj | from k1..kj] [limit N]`: one row per key, in key order, holding the key's parts and then
  the value's columns. `prefix` keeps the keys whose first j parts equal (are not distinct from, 11.2) the values
  given; `from` starts at the first key at or after the key of the values given and goes to the end; `limit` stops
  after N rows (N at least 1).
- `batch OP ; OP ...` of puts and deletes: all of them in one write transaction, in order, so all happen or none.

Values of the wrong type fail with 42804 before the first instruction (2.2), a wrong number of them with an error
that has no code. `[conf: kv/requests.kv]`

### 5.5 Collections (documents)
(Chapter 16.) A **collection** is a table (5.2) of documents: `CREATE COLLECTION profiles` makes the table
`CREATE TABLE profiles (id int, doc json NOT NULL, PRIMARY KEY (id))`, and the catalog holds nothing else. Each
document is one value: the key is `(id)` and the row is one `json` column holding the whole document's encoding
(3.3), so reading a document is one seek and writing one is one `put`. A table of any shape may have `json` columns;
a collection is only the common case with a name. (OUTLINE open question 8 weighed a second layout, one key per
leaf of every document, `(collection, id, path) -> scalar`: cheap reads of one field, a seek and a scan per whole
document, and a rewrite of many keys per change. platodb stores whole documents and lets an index hold the paths
that queries need.)

A **path index** is a secondary index (5.3) whose term is a path of a `json` column rather than a column:
`CREATE INDEX profiles_city ON profiles (JSON_VALUE(doc, '$.city'))`, optionally `RETURNING` a type of 2.1 other
than `json` and `bytes`, and optionally `DESC`. Its definition is kept in the catalog in a canonical form, the path
in its canonical text (13.4.4) and `RETURNING` only when the type is not `text`:
`CREATE INDEX profiles_age ON profiles (JSON_VALUE(doc, '$.age' RETURNING int))`. Each row has one entry, as 5.3
says, with the term's value in place of a column's: `JSON_VALUE` of the row's document with NULL ON EMPTY and
NULL ON ERROR (13.4.4), so a document without the path, or with something there that is not one scalar of the
type, has an entry with NULL. Terms of columns and paths may be mixed. The value is computed by the same functions
the VM runs for `json_path` and `json_scalar` (8.2.12), in the writing programs and in `platodb check`.
`[conf: sql/json.sql]`

### 5.6 Graphs
(Chapter 17.) A **property graph** is a definition over tables (5.2) that already exist, as SQL/PGQ (ISO/IEC
9075-16:2023) defines it; it stores no rows of its own. Its **vertices** are the rows of its vertex tables, each
named by its primary key, which MUST be one column. Its **edges** are the rows of its edge tables; an edge table
names a **source** column and a **destination** column, each holding the key of a row of a vertex table of the
graph (`REFERENCES`), of the same type. The other columns of a row are the vertex's or edge's **properties**; the
table's name is its **label**. A table may be a vertex table and an edge table of the same graph.

The layout that makes walking cheap is the edge table's own: a key that begins `(source, destination)` puts every
edge of one source in one run of keys, the keys that start with the source's key encoding (3.2.6), and `expand`
(9.3) copies that run in key order. Walking from destination to source needs the same for the other column. For
each direction `from -> to` of each edge table, the **adjacency keyspace** is the first that exists of: the table,
if its primary key begins `(from, to)`; a non-unique index (5.3) whose first column is `from`, ascending, and whose
next key part is `to`, ascending (an index on `(from)` when the primary key begins with `to`, since its key is then
`(from, to, ...)`, or an index on `(from, to, ...)`). In each, the neighbor is key part 1. The edge's row is the
pair itself when the adjacency keyspace is the table, and is found through the entry's value (5.3) when it is an
index. `CREATE PROPERTY GRAPH` makes the index each direction lacks, named `table_from` for an index on `(from)` and
`table_from_to` for one on `(from, to)`, and fills it in the same transaction (42P07 if the name is taken). For
the social app's `follows (src, dst, since, PRIMARY KEY (src, dst))` that is `follows_dst` on `(dst)`, whose keys
are `(dst, src, dst)`; ArangoDB's edge index keeps `_from` and `_to` sub-indexes for the same reason.

The definition is kept as a row of an ordinary table, `platodb_graph (name text, definition text NOT NULL,
PRIMARY KEY (name))`, made with the first graph, as statistics are rows of `platodb_stat` (5.8); the store and
the catalog do not change. The definition is in a canonical long form, every key written out: `CREATE PROPERTY
GRAPH social VERTEX TABLES (users KEY (id)) EDGE TABLES (follows KEY (src, dst) SOURCE KEY (src) REFERENCES users
(id) DESTINATION KEY (dst) REFERENCES users (id))`. Graphs, tables and indexes share one namespace of names
(42P07). `DROP PROPERTY GRAPH name` deletes the row; the tables and the indexes stay. `REFERENCES` is a promise
the front end keeps no watch over, as a foreign key with enforcement off: an edge whose vertex row is missing is
found by a walk, and a pattern that reads that vertex's properties skips it (13.4.5). Dropping a table a graph
uses leaves the graph, whose queries then fail with 42P01. `[conf: sql/graph.sql]`

### 5.7 Columnar layout
(Chapter 19.) A table (5.2) may have a **column copy**: its rows kept a second time, column by column, in a
keyspace of its own named `TABLE_columns`, of key types `(int, bytes)` and value type `(bytes)`, whose catalog
definition (5.1) is `COLUMNS OF TABLE`. The rows, in key order, are cut into **groups**; for each group the copy
holds a **header** and one chunk (3.4) per **copy column**: the table key's parts first, then the row's columns
(5.2), so that every column of the table, its key included, can be read without the rows. Keys:

```
(0, first) -> header: (rows, key_parts, dirs, columns, then per column: nulls, min, max)
(i, first) -> the chunk of copy column i - 1, for i = 1 .. columns
```

`first` is the table key of the group's first row. Part 0 sorts first, so the headers lie together, and so does
each column's chunks: a scan of two columns reads the pages of those two columns and the headers only. In a
header, `rows` is the group's row count (1 or more), `key_parts` how many copy columns are the key's, `dirs` the
key's directions (bit i set: part i descending, 3.2.5), and for each column the NULL count and the column's
**zone map**: the smallest and the largest value that is not NULL, in the order of 3.2 (11.3), or two NULLs when
the group has no value in that column. Rules a well-formed copy keeps, which `platodb check` tests (4.11): each
group's chunks decode to its row count; its header's NULL counts and zone maps are its values'; its first key is
its first row's key; groups do not overlap and keys rise across them; and the copy's rows, put back together, are
the table's rows, byte for byte.

**Upkeep.** The copy is written in the same transaction as the table, by the programs SQL compiles (13.4.8), with
`col_put` and `col_delete` (8.2.15): a row put or deleted in the table is put or deleted in the copy, so the copy
is never behind and a crash leaves both or neither (12.4). A row goes into the last group whose first key is not
after its key, or into the first group. Writing a row rewrites its group: every chunk is decoded, changed, encoded
again (3.4), and the header rewritten; that is the copy's write cost. A group grows to 1,024 rows by appends in key
order: a row after the last row of a full last group starts a new group. A group that grows past 2,048 rows by
inserts in its middle splits into two halves; a group whose last row is deleted is removed. The key of a group
moves when its first row changes. These rules fix the copy's bytes as a function of the table's history, the same
on every build. Only the copy's table writes it: a SQL statement that names the copy fails with 42809 (`"posts_columns"
is the column copy of table "posts", not a table`), and so does a `write` cursor on it (2.3.4).

**Layouts.** A table's **layout** is `auto` (the default), `rows` or `columnar`, kept in its definition as a
`WITH (layout = ...)` clause when it is not `auto`. `columnar` means the table has a copy; `rows` that it has
none; `auto` that the host decides, by the policy of 13.4.8. `CREATE TABLE ... WITH (layout = columnar)` makes
the copy with the table; `ALTER TABLE t SET (layout = x)` builds or drops it, in one transaction, and rewrites the
definition; a value other than the three is 22023. `DROP TABLE` drops the copy too. The layout never changes an
answer: a query reads the copy or the rows, as the planner chooses (13.4.8), and gets the same rows. The rows stay
the table's truth; the copy can always be dropped and built again from them. SQL Server's nonclustered
columnstore index on a rowstore table and Oracle's In-Memory column store keep a copy the same way, inside the
transaction; TiFlash keeps its columnar replica asynchronously. `[conf: sql/columns.sql]`

### 5.8 Stored programs
(Chapter 11.) A database file can keep programs, as a jar keeps class files. They live in the catalog tree, whose
root the file header names (4.2, offset 40; 0 while the file has none), under the key `('program', NAME)` (3.2),
with a row (3.1) of one `bytes` column: the program's container (6.1). Storing a program verifies it first and
replaces a program of the same name. Loading one decodes and verifies it again, every time: whoever can write the
file can write these bytes, and a page checksum (4.3) proves only that the bytes are the ones written, not that a
verifier ever saw them. `platodb check` counts the catalog's pages (4.11). The catalog's other entries are keyspaces
(5.1, chapter 12), tables (5.2, chapter 13) and indexes (5.3, chapter 14). (Chapter 15.) Statistics are rows of
an ordinary table, `platodb_stat` (13.4.3), not catalog entries. (Chapter 17.) So are property graphs' definitions,
in `platodb_graph` (5.6). Triggers and check functions as stored programs are not in this edition.
`[conf: platodb-cli/tests/stored.rs]`

---

## 6. The program format

The counterpart of the JVM class file: the unit that is stored, loaded, verified and run.

### 6.1 Program container
(Chapter 9.) A program file (`.pbc`) is:

```
offset size field
     0    4 magic    00 70 62 63 ("\0pbc")
     4    2 version  u16le, 1
     6    2 flags    u16le, 0
     8    . sections 1 to 5, each once, in this order, then
              section 6 if the program declares results:
              id:u8  length:varint  body (length bytes)
   n-4    4 crc32c   u32le, CRC32C (4.3) of bytes 0..n-4
```

```
id  section    body
 1  name       1 to 64 bytes of A-Z a-z 0-9 _ . -
 2  constants  one row (3.1): the constant pool
 3  registers  count:varint, then one byte per register
 4  cursors    count:varint, then per cursor: mode:u8,
               keyspace length:varint, keyspace (UTF-8)
 5  code       count:varint, then the instructions (6.5)
 6  results    count:varint, then per column: type:u8,
               name length:varint, name (UTF-8)   (6.6)
```

Every number is written in its shortest form, and a loader MUST reject any other (3.1), so a program has exactly
one encoding. The leading zero byte tells a program from platodb assembly, which never starts with one. The CRC32C
detects damage; it is not a defence against a hostile file, whose author can compute it (chapter 11).

### 6.2 Constant pool
(Chapter 9.) The constants a program loads, in order, numbered `k0` up; stored as one row (3.1), so with a row's
rules: at most 4,096 constants, canonical NaN only, `-0.0` kept.

### 6.3 Register declarations
(Chapter 9.) One byte per register: the type in bits 0 to 6 (1 `bool`, 2 `int`, 3 `float`, 4 `text`, 5 `bytes`,
6 `timestamp`) and bit 7 set for a parameter (2.2). At most 65,535 registers. (Chapter 11.) The declarations are
all the verifier needs about types (10.3); what it infers about the rest (cursor states, NULLs) is not stored.

### 6.4 Cursor declarations
(Chapter 9.) Per cursor: the mode (0 `read`, 1 `write`) and the keyspace's name. At most 255 cursors. (Chapter
12.) The name follows 2.4; whether such a keyspace exists is not a question for the loader or the verifier but for
the catalog when the program runs (2.3). (Chapter 14.) Mode 2 is a sorter (2.3.1), whose name MUST be empty; a
loader rejects a sorter with a name, and a read or write cursor without one. (Chapter 15.) Mode 3 is a hash table
(2.3.2), with an empty name too. (Chapter 16.) Mode 4 is an item cursor (2.3.3); its name is a SQL/JSON path's text,
which MUST parse (13.4.4), or the loader rejects the program. (Chapter 19.) Mode 5 is a column cursor
(2.3.4), whose name is a column copy's keyspace (5.7). (Chapter 23.) Mode 6 is a group table (2.3.5), whose name
is its run's registers (`r4 r5 r6`), which MUST name declared registers, each once; a sorter's name may be `top N`
(2.3.1).

### 6.5 Code
(Chapter 9.) At most 1,000,000 instructions, numbered from 0. An instruction is its opcode byte (8.3) followed by
one varint per operand slot: a register, cursor or constant is its number; a run of registers `rA..rB` is two
slots, `A` and the count `B - A + 1`; a jump target is the index of an instruction (not a byte offset); a number
is itself; a mode is 0 (`read`) or 1 (`write`). Example: `seek_ge c0, r3, L16` is `34 00 03 10`; `emit r8..r10`
is `50 08 03`.

### 6.6 Metadata
(Chapter 9: the name, section 1.) (Chapter 13.) Section 6, **results**: the columns of the rows the program emits,
each a type (the byte of 6.3, without bit 7) and a name of 1 to 64 bytes of UTF-8 with no control characters
(SQL's names: `name`, `?column?`, `Score`). Between 1 and 4,096 columns. A program with no results section declares
nothing about its rows (the programs of chapters 9 to 12 and the key-value front end); its file is unchanged, so
format 1 still describes it, and a loader takes section 6 only when the byte after section 5 is 6. Parameter types
are the register declarations' (6.3). (Chapter 22.) A program carries no source text: the wire protocol's Describe
(13.7) answers from the parameter registers' types and from this section's results, and a server keeps a prepared
statement's text beside its program, where its errors' positions and its recompiling (13.3) need it.

### 6.7 Loading
(Chapter 9.) A loader MUST check, and reject with an error naming the offset (or the instruction) and the rule: the
magic, the CRC32C, the version, zero flags, the five sections in order with their exact lengths, then section 6 or
nothing (chapter 13), the name's characters, the results' types and names, the constants as a row, each register's type byte, each cursor's mode and keyspace name
(2.4; until chapter 12 only `kv`), the limits of 6.2 to 6.5, every opcode, and every operand: registers, cursors and
constants below their counts, a register run of at least one register inside the register file, jump targets below
the instruction count, numbers below 4,096, modes 0 or 1. Unused operand slots do not exist in the bytes. These
checks make every index the interpreter uses valid, so a loaded program cannot make it read outside its arrays; they
do not make the program sensible, which is verification (chapter 10 of this spec, chapter 11 of the book). A loader
MUST NOT panic or crash on any input. `[conf: platodb-vm/tests/roundtrip.rs]` (10,000 damaged files.)

---

## 7. platodb assembly

The textual form of programs (like Jasmin for the JVM, WAT for WebAssembly). `EXPLAIN` prints it; `platodb asm`
assembles it; disassembling and reassembling MUST reproduce the program bytes exactly.

### 7.1 Lexical structure
(Chapter 9.) A source file is UTF-8 text, one directive or instruction per line (LF or CR LF). `;` starts a
comment that runs to the end of the line, except inside a quoted literal. Registers are `r` and a decimal number
(`r10`), cursors `c0`, constants `k0`. Labels are names (`[A-Za-z_][A-Za-z0-9_]*`). Literals are the value
literals of the CLI: `NULL`, `true`, `false`, `42`, `-7`, `2.5`, `-0.0`, `1e300`, `nan`, `inf`, `-inf`, `'text'`
(with `''` for a quote and `\xNN`, `\\` as escapes), `x'00ff'` (bytes), `ts:1796169600000000` (timestamp,
microseconds since 1970). (Chapter 16.) `json'{"a": [1, 2.5]}'`: a document, JSON text (3.3) quoted as text is.

### 7.2 Directives
(Chapter 9.) All directives come before the first instruction.

```
.program NAME             the program's name (6.1); exactly once
.param rN TYPE            a parameter register (2.2)
.reg rN TYPE              a register
.const kN LITERAL         a constant (6.2)
.cursor cN KEYSPACE MODE  a cursor (2.3) on a keyspace (2.4):
                          read or write; columns, a column
                          cursor on a column copy (chapter 19)
.result NAME TYPE         a result column (6.6), in order
                          (chapter 13)
.sorter cN                a sorter (2.3.1) (chapter 14)
.hash cN                  a hash table (2.3.2) (chapter 15)
.items cN 'PATH'          an item cursor (2.3.3) over the items of
                          a SQL/JSON path (chapter 16)
.sorter cN top N          a top-N sorter (2.3.1) (chapter 23)
.group cN rA rB ...       a group table (2.3.5) keeping the values
                          of rA, rB, ... per group (chapter 23)
```

Registers, constants and cursors are declared in order, each number one more than the last: the text says which
number each gets. A result's name that is not a plain name (7.1) is written as a text literal: `.result
'?column?' int`. The disassembler prints `.result` lines after the cursors.

### 7.3 Instructions
(Chapter 9.) `[label:] name operand, operand, ...`. A label names the next instruction; a line may hold only a
label. Operands are written as in 7.1; a run of registers is `rA..rB`; a jump target is a label; a constant operand
is `kN` or a literal, which the assembler adds to the pool, once per distinct encoding, after the declared
constants.

### 7.4 Grammar

```
file       = { line } .
line       = [ label ":" ] [ directive | instruction ] [ comment ] EOL .
directive  = ".program" name | (".param" | ".reg") reg type
           | ".const" const literal | ".cursor" cursor keyspace mode .
instruction = opname [ operand { "," operand } ] .
operand    = reg | reg ".." reg | cursor | const | literal | label
           | number | mode .
reg = "r" digits .  cursor = "c" digits .  const = "k" digits .
type = "bool" | "int" | "float" | "text" | "bytes" | "timestamp" .
mode = "read" | "write" .  comment = ";" { any } .
```

### 7.5 Round-trip rule
(Chapter 9.) For every program P a loader accepts, assembling the disassembly of P MUST give exactly the bytes of
P, and disassembling that again MUST give the same text. The disassembler writes every declaration, every
constant as `.const` (so the pool keeps its order and its duplicates), jump targets as labels `L<index>`, and
each instruction's index as a comment. `[conf: platodb-vm/tests/roundtrip.rs]` (the hand-written programs, 2,000
random programs, and every damaged file that loads.)

### 7.6 An annotated example
(Chapter 9.) The sessions whose token is in `[from, to)` and that expire before a moment
(`code/ch09-bytecode/scan.pasm`, abridged):

```
.program scan
.param r0 text          ; from
.param r1 text          ; to (excluded)
.param r2 timestamp     ; before
...
.cursor c0 kv read
        begin read
        open c0
        make_key r3, r0..r0
        make_key r4, r1..r1
        seek_ge c0, r3, done    ; first key >= from, or done
loop:   key r5, c0
        ge r6, r5, r4           ; encoded keys compare as values
        jump_if r6, done
        value r7, c0
        column r10, r7, 1       ; expires
        lt r6, r10, r2
        jump_if_not r6, skip    ; false or NULL: skip
        key_column r8, r5, 0
        column r9, r7, 0
        emit r8..r10
skip:   next c0, loop           ; back while there is a key
done:   halt
```

---

## 8. The instruction set

### 8.1 Format of instruction descriptions
Every instruction is described with these fields (as JVMS chapter 7 does):

```
name
  Operation     one line
  Format        opcode and operands, with encodings
  Operands      registers, cursors, constants, labels; their types
  Description   what it does, in terms of the state in chapter 2
  Verification  the constraints chapter 11 checks
  Errors        the error codes it can raise (chapter 12)
  Assembly      the platodb assembly form, with an example
  Since         the chapter (and format version) that adds it
```

### 8.2 Instruction categories
The proposal below is the plan's starting point; names and the final list are decided by the chapters.

Chapter 9 adds the instructions below. In the descriptions, `L` is a jump target, and "jump to L" means the
next instruction is L instead of the one after. Every instruction that writes a register writes its first
operand, and the write follows 2.2.

- 8.2.1 **Control** (chapter 9): `nop`. `halt`: the run ends; an open transaction commits. `jump L`.
  `jump_if r, L`: jump if r is true. `jump_if_not r, L`: jump if r is false or NULL (a filter keeps a row only
  when its test is true). `jump_if_null r, L`. (Chapter 11.) `loop r, L`: if r holds an `int` greater than 0,
  r = r - 1 and jump to L; otherwise (0, a negative number, NULL) go on. It is the counted loop of 10.6: the one
  backward jump that is neither `next` nor `prev`. `[conf: conformance/vm/verify.pasm]` (Chapter 14.) `fail k1,
  k2`: the run stops with an error whose SQLSTATE is the text constant k1 and whose message is the text constant
  k2. k1 MUST be one of 23502, 23505, 23514, 21000, 2201W, 2201X and P0001, the constraint and limit errors a front
  end raises and the class of a user's own (42P13 from the verifier otherwise): a program cannot pretend to be the
  machine failing. `[conf: conformance/vm/sorter.pasm]` There is no `call` or `return` (2.6).
- 8.2.2 **Registers and constants** (chapter 9): `load r, k`: r = constant k. `move r, s`: r = s. Parameters
  are registers (2.2), so there is no `load_param`, and registers start NULL, so there is no `set_null`.
  (Chapter 10.) `cast r, s`: r = s converted to the type r is declared with (11.6); 22003 or 42846 when it cannot
  be; (chapter 14) from text, 22P02, 22007 or 22008. `[conf: conformance/vm/casts.pasm]`
- 8.2.3 **Comparison** (chapter 9): `eq`, `ne`, `lt`, `le`, `gt`, `ge` `r, a, b`: r = the comparison of a and b,
  a `bool`, or NULL if a or b is NULL; values compare in the order of 3.2.1 (so encoded keys in `bytes` registers
  compare as the values they encode, 3.2). `[conf: conformance/vm/compare.pasm]` (Chapter 10.) `and r, a, b`,
  `or r, a, b` and `not r, a`: three-valued logic on `bool` operands (11.2); 42804 if an operand holds a value of
  another type. `is_distinct r, a, b`: true if a and b differ in the order of 3.2.1, a NULL and a non-NULL included;
  never NULL. Comparison rules in full: 11.3. `[conf: conformance/vm/logic.pasm]`
- 8.2.4 **Arithmetic** (chapter 9; chapter 10 adds `mul`, `div`, `rem`, `neg` and floats): `add`, `sub`, `mul`,
  `div`, `rem` `r, a, b` and `neg r, a`, on two `int`s or two `float`s (`rem` on `int`s only), with the rules of
  11.5; NULL if an operand is NULL; 42883 (`operator does not exist: int + float`) for any other pair of types.
  `[conf: conformance/vm/arith.pasm]` `[conf: conformance/vm/integers.pasm]` `[conf: conformance/vm/floats.pasm]`
- 8.2.5 **Text and bytes** (chapter 10): `length r, s`: the number of characters (Unicode scalar values) of text,
  or of bytes of `bytes` (11.7). `lower_ascii r, s`: the text with 'A' to 'Z' turned into 'a' to 'z' and nothing
  else changed, the fold of the `nocase` collation (11.4). Both: NULL for NULL, 42883 (`function length(int) does
  not exist`) for other types. `[conf: conformance/vm/text.pasm]` (Chapter 14.) `concat r, a, b`: text after
  text, or bytes after bytes (SQL's `||`). `starts_with r, a, b`: whether a begins with b, both text or both bytes;
  on two keys, whether the key a lies under the prefix b (3.2.6). `like r, a, b`: whether the text a matches the
  pattern b (11.7). All three: NULL if an operand is NULL, 42883 (`operator does not exist: int || text`) for other
  types. `[conf: conformance/vm/sorter.pasm]` TODO: `substr`.
- 8.2.6 **Keys and rows** (chapter 9): `make_key r, rA..rB`: r = the key (3.2, all components ascending) of the
  values in rA to rB. `make_row r, rA..rB`: r = their row (3.1). `column r, s, n`: r = column n of the row in s;
  `key_column r, s, n`: r = component n of the key in s; for both, NULL if s is NULL or has no column n (a row
  written before a column existed), 42804 if s is not `bytes`, XX001 if its bytes do not decode. (Chapter 10.)
  `make_key` fails with 54000 (`key of 523 bytes is over the limit of 512`) if the key is longer than 512 bytes,
  `make_row` if the row is longer than 1,000,000,000 bytes (3.5). `[conf: conformance/vm/types.pasm]`
  `[conf: conformance/vm/text.pasm]` (Chapter 14.) `desc_key r, s`: r = the key in s with every byte inverted,
  so each of its components becomes the same value descending (3.2.5); NULL for NULL, 42883 if s is not `bytes`.
  With `concat` on two keys, it builds a key whose parts have mixed directions: `make_key` the ascending parts, then
  `desc_key` and `concat` the others. A prefix is tested with `starts_with` on the key bytes (8.2.5) rather than
  part by part. `[conf: conformance/vm/sorter.pasm]`
- 8.2.7 **Cursors** (chapter 9; states in 2.3): `open c` (25P01 outside a transaction), `close c`.
  `first c, L` and `last c, L`: on the smallest (largest) key, or jump to L if there is none. `seek_ge c, r, L`:
  on the smallest key >= the key in r; `seek_le c, r, L`: on the largest key <= it; `seek_eq c, r, L`: on that
  key exactly; each jumps to L, leaving the cursor on no key, if there is none. `next c, L` and `prev c, L`: move
  to the next (previous) key and jump to L if there is one, so a loop's backward jump is the cursor's step. `key r,
  c` and `value r, c`: r = the current key, or the current value, as `bytes`.
  `[conf: conformance/vm/cursors.pasm]` (Chapter 14.) A sorter (2.3.1) takes `open`, `close`, `first`, `next`,
  `key`, `value` and `put`. `index_seek ct, ci, L` is an intrinsic (9.2). (Chapter 15.) A hash table (2.3.2) takes
  `open`, `close`, `put`, `seek_eq`, `next`, `key`, `value` and `next_batch`. A range of keys needs no new
  instruction: `seek_ge` to the lower bound, and a test of each key against the upper one (13.4.3); a strict lower
  bound (`>`) is a `seek_ge` and a test that skips the keys equal to it. There is no `delete_range`: a range is
  deleted one key at a time (chapter 23 lists it with what platodb leaves out).
- 8.2.8 **Writes** (chapter 9): through a `write` cursor c (25006 for a `read` cursor), which must be open; the
  key and the value come from `bytes` registers. `put c, k, v`: store v under k, replacing any value. `insert c, k,
  v`: the same, but 23505 (`duplicate key value violates unique constraint "kv"`, after the cursor's keyspace) if k
exists. `delete c, k`:
  remove k if it exists. `[conf: conformance/vm/txn.pasm]`
- 8.2.9 **Transactions** (chapter 9): `begin read`, `begin write` (12.1; 25001 inside a transaction; `begin
  write` creates the file's `kv` tree if it has none and, from chapter 12, a cursor of the program is on `kv`;
  `begin` looks up every cursor's keyspace, 2.3), `commit`, `rollback` (25P01 outside a transaction). A run
  that fails rolls its open transaction back (11.1). TODO(ch10): `savepoint`, `release`.
- 8.2.10 **Output** (chapter 9): `emit rA..rB` (2.7).
- 8.2.11 **Sorting and hashing:** (Chapter 14.) Sorting needs no instructions of its own: a sorter is a cursor
  (2.3.1), filled with `put` and read with `first`, `next`, `key` and `value`. Aggregates are ordinary instructions
  on registers (13.4.1 shows how the SQL front end writes them). (Chapter 15.) A hash table (2.3.2) is a cursor
  too: `put` builds it and `seek_eq` and `next` probe it, so a hash join needs one instruction more. `next_batch c,
  L`: put the next batch of hash table c in memory and jump to L; after the last batch, put batch 0 back and go on
  (2.3.2, 11.10). Either way c stands on no pair. A jump back by `next_batch` is a cursor step for 10.6.
  `[conf: conformance/vm/hash.pasm]` (Chapter 23.) `group c, k, L`: make the group of key k current in group table
  c (2.3.5), saving the run's registers into the group that was current; if the group exists, load its values and
  jump to L, else make it and go on with the registers unchanged. k MUST be `bytes` and not NULL (42804, as a key).
  After `group`, `first` and `next` on a group table, the run's registers may be NULL for the verifier (10.4).
  `[conf: conformance/vm/group.pasm]`
- 8.2.12 **Documents** (chapter 16). The four instructions below read a document (2.1.8, 3.3) through an item
  cursor (2.3.3). When one of them goes wrong in a way the data decides, it jumps to its label L; if L is the next
  instruction, it raises the error instead, so a program chooses per instruction whether an error is a value or a
  failure (SQL's ON ERROR, 13.4.4). 42804 (a register of another type than json) is always raised.
  `json_path c, r, L`: fills item cursor c with the items the cursor's path selects from the document in r, in
  order, and leaves c on no item; NULL in r gives no items; a strict path's structural errors (2203A, 2203C, 22039,
  22033) go to L. `json_one r, c, L`: r = the one item of c, or NULL if c has none; more than one goes to L with r
  NULL (22034, `JSON path expression must return single item`). `json_scalar r, s, L`: r = the JSON scalar item in
  s as a value of r's type, by writing it as text (a string as its characters, a number, `true`, `false`) and reading
  that text as 11.6 reads text for that type; JSON `null` and NULL give NULL. An array or object (2203F, `JSON path
  expression in JSON_VALUE must return single scalar item`) and text that does not read (22P02, 22003, 22007, 22008)
  go to L with r NULL. r MUST NOT be `json` or `bytes` (42804, in the verifier). `json_wrap r, c, n`: r = an array of
  c's items, in order (`[]` for none); with n = 1, a single item is not wrapped but is r itself (SQL's `WITH
  CONDITIONAL WRAPPER`); n is 0 or 1 (42P13). `first`, `next` and `value` read the items one by one.
  `[conf: conformance/vm/json.pasm]`
- 8.2.13 **Host calls** (chapter 10): `now r`: r = the run's time, a `timestamp` (13.2.1). `random r`: r = the next
  number of the run's generator, an `int` (13.2.2). Both get their value from the host (13.2), once per run.
  `[conf: conformance/vm/host.pasm]` There is no instruction that calls a host function by name; a plugin (13.8) runs
  before a program, never from one.
- 8.2.14 **Graphs** (chapter 17). `expand cs, ce, r`: sorter cs (2.3.1) holds every pair of ce's keyspace whose key
  starts with the key encoding of r, in key order: the edges of one vertex (5.6). An intrinsic; 9.3 gives its
  reference program and its rules. `[conf: conformance/vm/graph.pasm]`
- 8.2.15 **Columns** (chapter 19). On a column cursor c (2.3.4) standing on a group; n names a copy column (5.7),
  numbered from 0; a column past the group's columns is NULL in every row. Filters (one dispatch for the whole
  group): `sel_eq c, n, r`, `sel_lt`, `sel_le`, `sel_gt`, `sel_ge` keep, of the selected rows, those whose value in
  column n compares true with r by 11.3 (`eq`, `lt`, ...); NULL in the column or in r is never true. The zone map
  (5.7) answers first when it can: if no value of the group can pass, the selection is emptied, and if every row
  has a value that passes, it is kept, without reading the chunk. A dictionary chunk is tested once per entry, not
  once per row. Folds, into a register that holds the running result: `sel_count r, c`: r = r + the number of
  selected rows. `col_count r, c, n`: r = r + the number of selected rows whose column n is not NULL. `col_sum r,
  c, n`: adds each selected value that is not NULL to r by `add` (11.5), in row order, the first one replacing a
  NULL r; an `int` into a `float` register is cast first (11.6); an `int` overflow is 22003, as `add`'s. `col_min
  r, c, n`, `col_max r, c, n`: r = the smallest (largest) of r and the selected values that are not NULL, by 11.3; a
  NULL r is replaced by the first. With no selected row, a fold leaves r as it was (counts add 0) and reads no
  chunk. Rows: `row_first c, L`: c stands on the first selected row, or jumps to L if none. `row_next c, L`: c
  stands on the next selected row and jumps to L, or, after the last, goes on (as `next` does). `col r, c, n`: r =
  column n of the row c stands on. Writes, on a `write` cursor on a copy, in a write transaction (25006): `col_put
  c, k, v`: k and v are a table key and row (bytes); puts the row in the copy as 5.7 says, replacing a row with key
  k; a row whose shape is not the copy's (column count, key parts or directions) is 42809. `col_delete c, k`:
  deletes the row with key k from the copy, if there is one. `[conf: conformance/vm/columns.pasm]` `[conf:
  sql/columns.sql]`

### 8.3 Opcode table
(Chapter 9; chapter 10 adds 13 instructions, chapter 11 adds `loop`, chapter 14 the six below the table, chapter
15 `next_batch`, chapter 16 the four `json_` instructions, chapter 17 `expand`, chapter 19 the fifteen column
instructions, chapter 23 `group`.) Operands: `r` register, `rr` register run (two slots), `c` cursor,
`k` constant, `L` jump target, `n` number, `m` mode. Numbers not listed are not opcodes; a loader rejects them.
Source of truth: `platodb-vm/src/op.rs`, `OPS`.

```
op   name          operands  ch   op   name          operands  ch
0x00 nop                     9    0x28 make_key      r rr      9
0x01 halt                    9    0x29 make_row      r rr      9
0x02 jump          L         9    0x2a column        r r n     9
0x03 jump_if       r L       9    0x2b key_column    r r n     9
0x04 jump_if_not   r L       9    0x30 open          c         9
0x05 jump_if_null  r L       9    0x31 close         c         9
0x06 loop          r L       11   0x32 first         c L       9
0x10 load          r k       9    0x33 last          c L       9
0x11 move          r r       9    0x34 seek_ge       c r L     9
0x12 cast          r r       10   0x35 seek_le       c r L     9
0x14 and           r r r     10   0x36 seek_eq       c r L     9
0x15 or            r r r     10   0x37 next          c L       9
0x16 not           r r       10   0x38 prev          c L       9
0x18 eq            r r r     9    0x39 key           r c       9
0x19 ne            r r r     9    0x3a value         r c       9
0x1a lt            r r r     9    0x40 put           c r r     9
0x1b le            r r r     9    0x41 insert        c r r     9
0x1c gt            r r r     9    0x42 delete        c r       9
0x1d ge            r r r     9    0x48 begin         m         9
0x1e is_distinct   r r r     10   0x49 commit                  9
0x20 add           r r r     9    0x4a rollback                9
0x21 sub           r r r     9    0x50 emit          rr        9
0x22 mul           r r r     10   0x58 length        r r       10
0x23 div           r r r     10   0x59 lower_ascii   r r       10
0x24 rem           r r r     10   0x60 now           r         10
0x25 neg           r r       10   0x61 random        r         10

0x07 fail          k k       14   0x5a concat        r r r     14
0x1f starts_with   r r r     14   0x5b like          r r r     14
0x2c desc_key      r r       14   0x70 index_seek    c c L     14
0x3b next_batch    c L       15   0x68 json_path     c r L     16
0x69 json_one      r c L     16   0x6a json_scalar   r r L     16
0x6b json_wrap     r c n     16   0x71 expand        c c r     17

0x74 row_first     c L       19   0x7d sel_count     r c       19
0x75 row_next      c L       19   0x80 col_count     r c n     19
0x76 col           r c n     19   0x81 col_sum       r c n     19
0x78 sel_eq        c n r     19   0x82 col_min       r c n     19
0x79 sel_lt        c n r     19   0x83 col_max       r c n     19
0x7a sel_le        c n r     19   0x88 col_put       c r r     19
0x7b sel_gt        c n r     19   0x89 col_delete    c r       19
0x7c sel_ge        c n r     19

0x3c group         c r L     23
```

---

## 9. Intrinsics

An intrinsic is an instruction with a fast native implementation and a **reference semantics**: a program in core
instructions (chapter 9) that MUST produce the same registers, the same emitted rows, the same writes and the same
errors, in the same order. The conformance suite runs both and compares.

### 9.1 Rules for intrinsics
(Chapter 14.) An intrinsic `I` has a reference program `R(I)`: a sequence of core instructions, using registers of
its own that no other instruction of the program reads, that the intrinsic may be replaced by. **Expanding** a
program replaces each intrinsic by its reference program and renumbers the jumps. The two programs are equivalent
when, for every database, arguments and host, they give the same **observable** results: the rows emitted, in order;
the writes, and so the database file's contents at each commit; the error, by SQLSTATE and message, or none; and the
registers and cursors the rest of the program reads. Not observable: the number of instructions (steps, and so the
fuel used), the registers of the reference program, the pages fetched, the instruction an error names, and time.
An intrinsic MUST pass the verifier under the same rules as its reference program: the verifier's description of
the state after it (10.4) is at least as precise as after the reference program, and it MUST NOT be accepted where
the expanded program would be rejected. A program verified with intrinsics and the same program expanded are both
verified. A database may run every intrinsic as its reference program (`set_reference_intrinsics`, 13.3), which is
how the suite checks equivalence (14.5).

### 9.2 `index_seek`
(Chapter 14.) `index_seek ct, ci, L`: ci is a cursor on an index (5.3) standing on an entry, ct a cursor on the
index's table. ct moves to the row whose key the entry's value holds; if the entry's value is NULL (ci is on a
hole, 2.3) or the table has no such row, ct is left on no key (or, for a NULL, untouched) and the run jumps to L. Its
reference program, with `rV` and `rK` two `bytes` registers of its own:

```
        value rV, ci             ; the entry's value: (table key)
        column rK, rV, 0
        jump_if_null rK, L       ; a hole in the index
        seek_eq ct, rK, L        ; the row, or none
```

The verifier treats it as these four: ci MUST be on a key (24000), ct open (24000); after it ct is on a key on the
following edge, and on its old state or on no key on the jump edge. Neither cursor may be a sorter (42809). It saves
three dispatches per row, and the copies of the key between registers; SQLite's `DeferredSeek` does the same job.
An index whose entries hold a key that is not `bytes` fails with 42804, as `column` into `rK` would. `[conf:
conformance/vm/sorter.pasm]` `[conf: sql/*.sql, run both ways]`

### 9.3 `expand` (graph adjacency)
(Chapter 17.) `expand cs, ce, r`: cs is a sorter (2.3.1), ce a cursor on a keyspace (the adjacency keyspace of 5.6,
or any other), r a register of any type. cs is reset, as `open` resets a sorter, and then holds every pair of ce's
keyspace whose key starts with the key encoding of r alone (`make_key` of r, 3.2), with its value, in key order, and
stands before the first; a NULL in r selects the keys whose first part is NULL. ce is left on the first key past
those, or on no key. Its reference program, with `rV`, `rK` and `rP` three `bytes` registers of its own and `rB` a
`bool`, and with E the instruction after it:

```
        open cs                  ; an empty sorter
        make_key rP, r..r        ; the vertex's prefix
        seek_ge ce, rP, E        ; its first key, or none
L:      key rK, ce
        starts_with rB, rK, rP   ; still the vertex's?
        jump_if_not rB, E
        value rV, ce
        put cs, rK, rV           ; one edge, its row as the value
        next ce, L
```

Direction, labels and hops are the front end's (13.4.5): a direction is a choice of adjacency keyspace, a label a
choice of table, and a pattern of n hops n nested loops, each over a sorter `expand` filled. The verifier treats it
as these instructions (9.1): a transaction is needed (25P01), ce MUST be open (24000), cs MUST be a sorter and ce
MUST NOT be a temporary cursor (42809, `c1 is not a sorter, and expand fills a sorter`); after it cs is on no pair
and ce on a key or on none. The jump back in the reference program is `next`, a cursor step (10.6), so the
expanded program verifies for the reason a scan does. Copying the run into a sorter, rather than walking the
keyspace in place, frees ce for the next hop's `expand` while this hop's loop is still going, and makes a vertex's
edges a set the loop can read at its own pace; a vertex with more edges than sort memory spills (11.10).
`[conf: conformance/vm/graph.pasm]` `[conf: sql/graph.sql, run both ways]`

### 9.4 `column_scan` (vectorized)
(Chapter 19.) The column instructions (8.2.15) are **vectorized**: one dispatch filters or folds a whole group,
up to 2,048 rows (5.7), as MonetDB/X100's primitives work on vectors of about 1,000 values. They are not
intrinsics in the sense of 9.1: a chunk's bytes cannot be read by core instructions, so they have no reference
program. Their equivalence is stated against the rows instead: **a query planned on a column copy MUST give the
same rows, in the same order where the query fixes one, the same changes and the same errors as the same query
planned on the rows** (13.4.8). The batch is the group; the forms are the five filters and the five folds of 8.2.15;
NULLs follow 11.2, a filter never passing NULL and a fold skipping it, as SQL's aggregates do. Floating-point sums
are added in row order, the rows' key order within a group and the groups in key order, which is the order a scan
of the rows adds them in: the two plans give the same bits, not merely close values. An `int` sum overflows at the
same value either way (22003), though the instruction an error names differs. The suite checks the rule by
running every SQL case a second time with a copy on every table (14.5). Fuel counts one step per instruction plus
one per value a filter or fold looks at, and a run's counts include the groups, the chunks read, the filters the
zone maps answered and the values looked at (`Stats.groups`, `chunks`, `zone_skips`, `values`; 11.10).

### 9.5 Adding an intrinsic
TODO (a later update): what a plugin may and may not add.

---

## 10. Verification

### 10.1 Why verify
(Chapter 11.) A program may come from anyone: a stored program in a file someone sent (5.8), a plugin (13.5), a
client over the wire (chapter 21). The loader (6.7) makes every index valid, so no program can make the interpreter
read outside its arrays; it does not stop a program that reads a closed cursor, writes in a read-only transaction,
or never ends. An implementation MUST verify a program before it runs it, and MUST NOT run a program the verifier
rejects. A run of a verified program never raises an error of 10.3 to 10.5, and its steps are bounded (10.6). An
implementation may offer an unverified run for experiments, as the JVM offered `-Xverify:none`; such a run makes
every check of chapter 9 at run time and is not conforming. `[conf: conformance/vm/verify.pasm]`

Verification is a function of the program alone: not of its arguments, the database, the host or the platform.
Every implementation MUST give every program the same verdict, and for a rejected program the same code, instruction
and message (10.7).

### 10.2 Structural checks
(Chapter 11.) The loader's checks (6.7) come first and are not repeated. The verifier works on the **control-flow
graph**: one node per instruction, and an edge from each instruction to each one that can come next, the following
instruction and, for an instruction with a jump target, the target (`jump` and `halt` have no following edge; the
instruction after the last is the end of the run). Instructions no path from instruction 0 reaches are checked by
10.3 and 10.6 but not by 10.4 or 10.5. A verifier MUST bound its own work: platodb's spends one unit per instruction it
visits, plus one per cursor and tracked register in the state it carries, and rejects a program that needs more than
2^24 units with 54000 (`the program needs more than 16777216 units of verification work`), at no instruction.

### 10.3 Type checking of registers
(Chapter 11.) Every register has a declared type (2.2), so type checking needs no data flow: each instruction is
checked alone. An instruction that computes a value MUST, for every value its operand registers can hold (one of
their declared type, or NULL), compute one of the declared type of the register it writes; otherwise the program is
rejected with the error the run would raise: 42804 (`r0 is int, the value is text`; `argument of and must be bool,
not int`), 42883 (`operator does not exist: int + text`), 42846 (`cannot cast type bool to int`). Errors that depend
on the values (22003, 22012, 54000 for a key over 512 bytes) are not type errors (10.8). Instructions that read the
data (`column`, `key_column`) and the arguments are checked when they store (2.2). A key or row operand (`seek_*`,
`put`, `insert`, `delete`, and the source of `column` and `key_column`) MUST be a `bytes` register; the test of
`jump_if` and `jump_if_not` a `bool` register (`jump_if tests a bool, r0 is int`); the counter of `loop` an `int`
register. A write instruction (`put`, `insert`,
`delete`) MUST name a `write` cursor (25006, `cannot write through read cursor c0`). (Chapter 13.) In a program
that declares results (6.6), every `emit` MUST give as many registers as there are results (42804, `emit gives 2
columns, the results are 1`), each of its result's type (42804, `r3 is int, result 0 (name) is text`).
(Chapter 16.) `value` of an item cursor gives `json`; the document of `json_path` and the item of `json_scalar`
MUST be `json` registers (`json_path reads a json register, r0 is text`), the target of `json_one` and `json_wrap`
a `json` register, and the target of `json_scalar` one of `bool`, `int`, `float`, `text` or `timestamp`.

### 10.4 Cursor discipline
(Chapter 11.) The verifier computes, for each instruction, what is true on every path that reaches it, by
**abstract interpretation**: it runs the program on a description of all possible states instead of one state. A
description holds, for the transaction, the set of its possible states (none, read, write); for each cursor, the set
of its possible states of 2.3 (closed, on no key, on a key, on a hole); and for each register used as a key or a row,
whether it may be NULL. Instruction 0 starts with no transaction, every cursor closed, and every register possibly
NULL. Each instruction maps the description before it to one after it on each edge: `begin` sets the transaction and
closes every cursor; `commit` and `rollback` end it; `open` puts its cursor on no key and `close` closes it; a
positioning instruction (`first`, `last`, `seek_*`) leaves its cursor on a key on the following edge and on no key
on the jump edge; `next` and `prev` the reverse; `delete` adds "on a hole" to every cursor that may be on a key;
`jump_if_null r` makes r not NULL on its following edge; `make_key`, `make_row`, `key`, and `load` of a non-NULL
constant write a value that is not NULL, `value` one that is NULL only if its cursor may be on a hole, and every
other instruction one that may be NULL. Where edges meet (a **join point**), the descriptions are joined: each set
is the union of the sets on the incoming edges. The computation repeats until no description changes (a
**fixpoint**); every set only grows and is finite, so it ends.

Then each instruction is checked against its description, and MUST hold whatever the state: `key`, `value`, `next`,
`prev` need their cursor on a key or a hole, the positioning and write instructions need it open (24000); `open`,
`commit` and `rollback` need a transaction (25P01); `begin` needs none (25001); a key or row operand MUST NOT be
NULL (42804, `r0 may be NULL here, and a key or a row cannot`). The message says "is not" when the rule fails on
every path and "may not" when it fails on some: `cursor c0 is not open`, `cursor c0 may not be positioned on a key`.
(Chapter 12.) **Keyspace access rights:** a `write` cursor on `catalog` (2.4) is rejected with 42501
(`permission denied: "catalog" is a system catalog (c0 is a write cursor)`), whether or not it is ever opened: only
the host changes the catalog (5.1). A run without the verifier raises the same error at its `open`. Which keyspaces
exist is not verified, since the catalog may change between verifying and running (10.8). A cursor left open at the
end is closed by the end of its transaction (2.3), so nothing requires a `close`. (Chapter 14.) A sorter (2.3.1) is
a cursor here too, with two differences: `delete` puts no sorter on a hole, and an instruction that is not a
sorter's (2.3.1) is rejected with 42809 before any other rule. `index_seek` (9.2) needs ci on a key and ct open, and
leaves ct on a key on its following edge. `fail` has no following edge, like `halt`. `desc_key` and `concat` write a
value that may be NULL only if an operand may be. (Chapter 15.) A hash table (2.3.2) is a cursor here too, rejected
the same way for an instruction that is not its own; `seek_eq` and `next` treat it as they treat a keyspace, and
`next_batch` leaves it on no key on both its edges. (Chapter 19.) A column cursor (2.3.4) is rejected the same
way for an instruction that is not its own (42809). Its states are those of a keyspace cursor plus one, **on a
row**: `first` and `next` leave it on a key (a group) or on none; `row_first` and `row_next` put it on a row on
their following edge (`row_next`: on the jump edge) and back on its group on the other; a `sel_*` puts it back on its
group. `col` and `row_next` need it on a row, the filters and folds on a group (24000, `column cursor c0 is not on
a row`). A `col_put` or `col_delete` on a copy and a `first` on a column cursor of the same copy in one program
are rejected with 42P13 (`the program writes the column copy "t_columns" and scans it too`): a scan of groups that
its own writes split and move would have no stable order.

(Chapter 23.) A group table (2.3.5) is a cursor here too: `group` needs it open and leaves it on a key on both
edges; `first` and `next` move it as on a sorter; an instruction that is not a group table's is rejected with 42809
before any other rule. Since `group`, `first` and `next` load registers from a group the verifier cannot see, each
marks the run's registers as possibly NULL. `[conf: conformance/vm/group.pasm]` (`group_keeps_key`)

### 10.5 Write permission
(Chapter 11.) An `open` of a `write` cursor MUST NOT be reachable with a read transaction possible (25006, `cannot
open a write cursor in a read-only transaction`, or `in what may be a read-only transaction`). Since writes go
through open `write` cursors (10.3) and every cursor closes when its transaction ends, a verified program writes only
in write transactions. A program with no `write` cursor is read-only, which the host can see from its declarations
(6.4) without running it. (Chapter 19.) `col_put` and `col_delete` MUST NOT be reachable with a read transaction
possible (25006, `col_put writes, in a read-only transaction`).

### 10.6 Bounded execution
(Chapter 11; decision 5 of the plan: static bounds for counted loops, fuel for the rest.) A **backward jump** is
an edge from an instruction to itself or an earlier one. Every backward jump MUST be `next`, `prev` (a cursor step,
which the number of keys bounds), `next_batch` (chapter 15; at most 1,024 batches, 11.10) or `loop` (a counted loop, 8.2.1); any other is rejected with 42P13 (`a jump back
to instruction 3 must be a cursor step (next, prev) or a counted loop (loop)`). The **loop** of a backward jump
from s to t is t and every instruction from which s can be reached without passing t. It MUST have one way in, t:
no other instruction of the loop is instruction 0 or the target of an edge from outside the loop (42P13, `the loop
from instruction 5 back to 2 can be entered at instruction 3, not only at 2`). The register of a `loop` MUST NOT be
a parameter, MUST NOT be written by any instruction but `loop` and `load`, and no `load` of it may be inside the
loop (42P13). Then each time control enters a counted loop, its jump back is taken at most K times, K the largest
constant any `load` puts in the register.

If no loop steps a cursor, the verifier computes a **bound**: each instruction runs at most once per pass of every
loop around it, and a loop whose header has counted jumps back with constants K1, K2, ... makes at most 1 + K1 + K2
+ ... passes each time it is entered; the bound is the sum over the instructions of the product over their loops
(saturating at 2^64 - 1). No run of the program executes more steps. A loop through `next` or `prev` has no static
bound: the data decides, and fuel (11.10) stops it. (Chapter 17.) Neither has a program with `expand` (9.3), a loop
inside one instruction whose passes are a vertex's edges: its reference program steps a cursor, and fuel meters
both forms. (Chapter 19.) `row_next` is a cursor step (the selected rows bound it), and a program with a column
instruction has no static bound: its filters and folds loop over a group's rows inside one instruction. Termination of programs in general cannot be decided (Turing,
1936); these rules accept only programs whose termination is evident, and fuel covers the rest.

### 10.7 Verification errors
(Chapter 11.) A rejection is printed

```
rejected 24000: instruction 7 (key r2, c1): cursor c1 is not open
```

with the SQLSTATE and message the run would have raised for the same mistake where there is one (A.1), 42P13
(invalid_function_definition) for the loop rules, which have no run-time counterpart, and 54000 for the work limit
(10.2), which has no instruction. A program that breaks several rules is rejected for the lowest-numbered instruction
that breaks one, and at that instruction for the first in the order 10.3, 10.6, 10.5, 10.4 (types, then loops,
then the transaction, then cursors, then NULL keys). (Chapter 12.) A rule on the declarations, the catalog's write
cursor of 10.4, comes before all of them and names no instruction: `rejected 42501: permission denied: ...`.

### 10.8 What verification does not promise
(Chapter 11.) Errors that depend on values remain run-time errors: 22003 and 22012 (11.5), 23505 (8.2.8), 42P01 for
a keyspace that does not exist when the run begins (2.3; chapter 12), 54000 for
a key or row over its limit (3.5), 42804 for an argument or a column of the wrong type (2.2), XX001 for corrupt
data, 40001 and 55P03 from other connections (12.3, 12.5), 58030 from the disk. Fuel bounds the steps of a run, not
its time (an instruction may read many pages) or its memory. That a program does what its author meant is not
verified.

---

## 11. Execution semantics

### 11.1 The interpreter model
(Chapter 9.) The state of a run is the program counter (the index of the next instruction), the registers (2.2),
the cursors (2.3) and the transaction, if one is open. A **step** fetches the instruction the counter names, sets
the counter to the following index, and executes the instruction, which may set the counter again (a jump). A run
starts at instruction 0 with no transaction and ends at `halt`, or when the counter passes the last instruction,
which is the same as `halt`, or at the first error. At the end an open transaction commits; after an error it is
rolled back, so a failed run leaves no write behind (its emitted rows were already delivered). The number of
steps is part of a run's statistics, not of its result. Errors that the instructions of chapter 8 name carry a
SQLSTATE and the index and text of the failing instruction. (Chapter 11.) Only verified programs run (10.1). Each
run has **fuel**: a budget of steps the host sets (13.2.3). Before each step, if the run's fuel is used up, the run
fails with 54000 (`the run used up its fuel of 100000 instructions`) at the instruction that would have run, and its
transaction is rolled back; otherwise the step uses one unit. A run whose verified bound (10.6) is within its fuel
cannot run out and need not be metered (11.10).
`[conf: conformance/vm/txn.pasm]`

### 11.2 NULL and three-valued logic
(Chapter 10.) NULL stands for a value that is missing or unknown. Logic therefore has three values, true, false and
NULL ("unknown"), and the logic instructions follow Kleene's rules: false AND anything is false, true OR anything is
true, and any other combination with an unknown is unknown. `and` and `or` are symmetric; `not NULL` is NULL.

```
a      b      a and b  a or b  a is_distinct b
true   true   true     true    false
true   false  false    true    true
true   NULL   NULL     true    true
false  false  false    false   false
false  NULL   false    NULL    true
NULL   NULL   NULL     NULL    false
```

Every other instruction that computes a value gives NULL when an operand is NULL: comparisons (`eq NULL, NULL` is
NULL, not true), arithmetic, `cast`, `length`, `lower_ascii`. `is_distinct` is the comparison that never gives NULL
(SQL's `IS DISTINCT FROM`). `jump_if` jumps only on true and `jump_if_not` on false or NULL, so a filter keeps a row
only when its test is true. In keys, NULL is one value, lower than all others (3.2.1), and equal to itself, so a
keyspace holds at most one key whose component is NULL where all else is equal; a unique index that admits many
NULLs (SQL's default) is chapter 14's (5.3). (Chapter 14.) Aggregates skip NULL inputs: `count(x)` counts the
values that are not NULL, `count(*)` the rows; `sum`, `avg`, `min` and `max` of no values (or only NULLs) are NULL
(13.4.2).
`[conf: conformance/vm/logic.pasm]` `[conf: conformance/vm/compare.pasm]`

### 11.3 Comparison and ordering
(Chapter 10.) `eq`, `ne`, `lt`, `le`, `gt`, `ge` and `is_distinct` compare in one order, the value order of 3.2.1,
which is the order of encoded keys. A comparison in registers and a comparison of keys never disagree. Within a
type: `false` < `true`; ints and timestamps as numbers; floats -inf < negative numbers < zero < positive numbers <
+inf < NaN, with -0.0 = 0.0 and NaN = NaN; text by its UTF-8 bytes (11.4); bytes by memcmp, a prefix first. Across
types, by type: NULL, bool, int, float, text, bytes, timestamp. So `lt` of the int 1 and the float 0.5 is true:
every int is below every float. The machine never converts a value in order to compare it; a front end that means
a numeric comparison of an int and a float casts first (11.6). (Chapter 14.) SQL's `ORDER BY` puts NULLs last when
ascending and first when descending (PostgreSQL's default), the opposite of the key order; the SQL front end adds a
`bool` part to each sort key in front of the value to place them (13.4.2), so the order of keys stays one order.
`[conf: conformance/vm/compare.pasm]` `[conf: conformance/vm/floats.pasm]`

### 11.4 Collation
(Chapter 10.) A **collation** is a rule for the order of text. platodb has two, and neither depends on the
platform, the locale, the C library or any other library's version:

- `binary`: the order of the UTF-8 bytes, which is the order of the code points. 'Z' (5A) < 'a' (61); 'a' > 'B';
  'é' (C3 A9) > 'f' (66); '1-1' < '11' because '-' (2D) < '1' (31).
- `nocase`: both texts folded with `lower_ascii` (8.2.5), then compared as `binary`. 'PUNE' equals 'pune'; 'É' does
  not equal 'é' (only A to Z fold); '_' (5F) sorts before 'a' (61) under `nocase` although it sorts after 'A' (41)
  under `binary`. Keys under `nocase` hold the folded text (3.2.4).

An implementation MUST NOT use the operating system's, the C library's or ICU's collation for either. Their orders
change between versions, and keys written in the old order are then out of order for every new search (glibc 2.28
changed the order of '1-1' and '11' in en_US.UTF-8). Collations that follow a language are not part of this
specification. `[conf: conformance/vm/text.pasm]`

### 11.5 Integer and floating-point arithmetic
(Chapter 10.)

11.5.1 **Integers.** Results are exact or an error. `add`, `sub`, `mul` and `neg` raise 22003 (`integer out of
range`) when the exact result lies outside -2^63 to 2^63-1, never a wrapped number. `div` truncates toward zero (-7
div 2 = -3); `rem` has the sign of the dividend (-7 rem 3 = -1, 7 rem -3 = 1), so that `a = (a div b) * b + (a rem
b)`. A divisor of zero raises 22012 (`division by zero`) for both. -2^63 div -1 raises 22003; -2^63 rem -1 is 0.
`[conf: conformance/vm/integers.pasm]`

11.5.2 **Floats.** IEEE 754 binary64. Each instruction is one IEEE 754 operation, rounded to nearest, ties to even,
done in the order the program gives. An implementation MUST NOT reassociate operations, contract a multiply and an
add into one fused operation, or compute in a wider format: `(0.1 + 0.2) + 0.3` is 0.6000000000000001 and `0.1 +
(0.2 + 0.3)` is 0.6, and both MUST come out so everywhere. Errors follow PostgreSQL (`float.h`, `float8_pl` to
`float8_div`): 22012 (`division by zero`) when the divisor is zero and the dividend is not NaN; 22003 (`value out of
range: overflow`) when the result is infinite and no operand is; 22003 (`value out of range: underflow`) when `mul`
gives zero from two non-zero operands, or `div` gives zero from a non-zero dividend and a finite divisor.
Infinities and NaN that come in may go out without an error: inf - inf and 0 * inf are NaN, inf + inf is inf, NaN
div 0 is NaN. `neg` flips the sign only (`neg 0.0` is -0.0). Every NaN written to a register is the canonical NaN
(2.1.4), whatever sign and payload the CPU gave it (an x86-64 CPU sets the sign, an arm64 CPU does not).
`[conf: conformance/vm/floats.pasm]`

11.5.3 **No platform maths.** Functions whose results differ in the last bits between C libraries and CPUs (exp,
log, sin, pow, cbrt and the like) are not instructions. An instruction that adds one MUST define its result bit
for bit: the correctly rounded result, or one published algorithm carried out in the operations of 11.5.2 (as Java's
`StrictMath` does with fdlibm). Square root is correctly rounded by IEEE 754 itself and needs no such rule.

11.5.4 **Sums.** An instruction or program that adds many values (aggregates, chapter 14; the column scan, chapter
19) adds them one at a time in the order they reach it, which for a scan is key order, with one rounding per
addition.

### 11.6 Casts
(Chapter 10.) `cast r, s` converts s to the type r is declared with:

```
from       to         rule
NULL       any        NULL
any        its type   the same value
int        float      the nearest double, ties to even:
                      2^53+1 becomes 2^53
float      int        the nearest integer, ties to even: 2.5 -> 2,
                      3.5 -> 4, -2.5 -> -2; 22003 unless
                      -2^63 <= result < 2^63 (NaN and infinities
                      included)
int        timestamp  the same number of microseconds
timestamp  int        the same number
int        text       decimal: '-42'
float      text       the literal of 7.1 (below)
bool       text       'true', 'false'
json       text       the document as text (3.3)
json       bytes      its encoding (3.3)
text       json       the text read as JSON (3.3); 22P02
bytes      json       the bytes, if they are an encoding that 3.3
                      accepts; 22P03 (chapter 16)
others                42846: cannot cast type bool to int
```

A float as text is the shortest decimal that reads back as the same double, with its sign. If the value is zero or
`1e-4 <= |x| < 1e16`, it is written in positional notation with at least one digit after the point (`100.0`,
`0.30000000000000004`, `-0.0`, `0.0001`); otherwise as digits with an exponent and no `+` (`1e300`, `1e16`,
`9.999e-5`). The others are `inf`, `-inf` and `nan`. `[conf: conformance/vm/casts.pasm]` (Chapter 13.) The SQL front
end reads a text *literal* as a number, a boolean, a timestamp or bytes when it compiles (13.4), so `'42'::int` is a
constant 42; a text *value* in a register still has no cast to a number. (Chapter 14.) `cast` from text applies the
same input rules at run time, one function for both (`platodb_vm::input`): to `int`, decimal digits with an
optional sign and surrounding spaces (22P02; 22003 out of range); to `float`, a decimal number or `nan`, `inf`,
`infinity` with an optional sign (22P02); to `bool`, `t`, `true`, `yes`, `on`, `1` and `f`, `false`, `no`, `off`,
`0`, in any case (22P02); to `timestamp`, `YYYY-MM-DD[ HH:MM[:SS[.ffffff]]]` with a space or `T` (22007; 22008 for a
field out of range: month 13, February 30); to `bytes`, `\x` and hex digits, else the text's UTF-8. The message is
PostgreSQL's: `invalid input syntax for type int: "x"`. `[conf: sql/text.sql]`

### 11.7 Text
(Chapter 10.) Text is a sequence of Unicode scalar values, held in registers and stored as UTF-8. A decoder MUST
reject bytes that are not UTF-8 (XX001, 3.1 and 3.2.4), so no instruction ever sees invalid text. `length` counts
characters: 'é' is 1, '漢字' is 2; for `bytes` it counts bytes: x'c3a9', the UTF-8 of 'é', is 2. Text is never
normalized: 'é' written as U+00E9 and as 'e' followed by U+0301 are different text, of lengths 1 and 2, and compare
as their bytes. Limits (3.5): a key is at most 512 bytes and a row at most 1,000,000,000; beyond them `make_key`,
`make_row`, `put` and `insert` raise 54000. (Chapter 14.) `like` matches text against a pattern character by
character, case-sensitive and without a locale: `%` matches any run of characters (none included), `_` exactly one
character, and a backslash makes the character after it plain (`'100\%'` matches only `100%`; PostgreSQL's
default escape). The whole text must match. A pattern ending in a lone backslash matches nothing more. `concat` of
text is the characters of both in order; of bytes, the bytes. `[conf: conformance/vm/text.pasm]`
`[conf: sql/text.sql]`

### 11.8 Errors and statement atomicity
(Chapter 10.) A run that raises an error stops at the instruction that raised it (2.8). The transaction open at
that moment is rolled back, so none of its writes remain; transactions the program committed before it stay
committed, and rows it emitted have already been delivered (2.7). No instruction turns an error into a value: there
is no NULL, wrapped number or infinity in place of 22003 or 22012. `[conf: conformance/vm/txn.pasm]`

### 11.9 Determinism
(Chapter 10; decision 14 of the plan.) The result of a run, meaning its rows, its counts and its error, is a
function of four things: the program, its arguments, the snapshot it reads (2.5), and the two answers of its host
(13.2). Nothing else may change it: not the operating system, the CPU, the build target (native or WebAssembly),
the size or policy of the page cache (13.1.1), how long the run takes, thread scheduling, the order in which a hash
table iterates, the locale, or the version of the C library. The rules that make this hold are canonical NaNs
(2.1.4), one rounding per float operation (11.5.2), no platform maths (11.5.3), collations without a locale (11.4),
and the clock and randomness only through the host (13.2). Builds of one implementation MUST also write the same
bytes to the database file and the WAL for the same run (4.1); the conformance suite compares them (14.6).
Recording the host's answers in the WAL, so that a replica can replay a transaction, is not part of format 1.

### 11.10 Resource limits
(Chapter 11.) Fuel is counted in steps (11.1), one per instruction whatever it costs, so that running out happens at
the same instruction on every implementation and platform (11.9); time is not deterministic and is not a limit of
the VM (a host may still give up on a run, which is then not a result). An implementation may skip the counting when
the bound of 10.6 is within the fuel, and may count in larger units (per loop pass) as long as the error is raised at
the same instruction with the same fuel. (Chapter 14.) **Sort memory.** A sorter (2.3.1) keeps pairs in memory
up to the run's sort memory, which the host gives (13.2.4, 4 MiB by default, PostgreSQL's default `work_mem`). A
pair costs its key's and value's lengths plus 32 bytes. When a `put` would take the pairs in memory over the limit
(and there is at least one), they are first sorted and written out as a **run**, a sorted sequence, to a scratch
file the host gives, and memory starts again empty. A run is the pairs one after another, each as a varint length
and the key's bytes, then a varint length and the value's bytes, written in pages of 4,096 bytes (the last one may
be short). The first `first` writes what is left in memory as the last run, if any were written, and then merges
all the runs in one pass: each run is read one page at a time, and the smallest key among the runs' next pairs
comes next, the earlier run on a tie, so the merge is stable. A run's counts (`Stats`) include the pairs sorted, the
runs written, and the pages written and read. Spilling changes those counts and nothing else: the rows, their order
and the errors are the same with any sort memory. The moment a sorter spills is a function of its pairs and the
limit alone, so every build spills the same runs. Scratch files are not part of the database and are removed when
the sorter is dropped. The merge is one pass however many runs there are, each with one page in memory; platodb
has no merge in several passes (chapter 23 lists it with what platodb leaves out). (Chapter 23.) A top-N sorter
(2.3.1) never spills, and a group table (2.3.5) never spills either: it keeps every group in memory whatever the
query memory, as PostgreSQL's hash aggregation did before version 13, so the SQL planner chooses it only when the
groups it expects fit (13.4.2). Compiled code (13.6) counts fuel a block at a time, as this section allows: the
error is raised at the same instruction, with the same fuel, as by the interpreter. (Chapter 15.) **Hash memory.**
Each hash table (2.3.2) has the same budget as a sorter, the run's query memory, and a pair costs it the same:
its key's and value's lengths plus 32 bytes. The pairs are split into batches by the CRC32C (4.3) of the key's
bytes: a pair belongs to batch `crc32c(key) mod b`, where b, the number of batches, is a power of two, 1 to begin
with. Batch 0 is kept in memory; a pair of another batch is appended to that batch's scratch file, in the format
of a sorter's runs (varint length and key, varint length and value, in pages of 4,096 bytes). When a `put` takes
the memory over the budget, b doubles (up to 1,024) and the pairs in memory that now belong to another batch go
to its file; a pair already on file whose batch changed moves when its file is next read. A key that alone
outgrows the budget stays in memory, since no number of batches would split it. `next_batch` writes batch 0 to a
file the first time it leaves, then reads the next batch's file into memory. A run's counts (`Stats`) include the
pairs hashed, the batches, and the pages written and read. As with sorters, the batches change those counts and
nothing else: the same probes find the same pairs, in the same order, on every build, since CRC32C has no seed.
(Chapter 16.) `json_path` counts the items each run selects (`Stats.json_items`, printed as "items from paths"):
one instruction can touch many bytes of a document, and fuel does not see that. (Chapter 17.) `expand` costs one
step and one more per pair it copies, so a walk through a dense graph pays for every edge it touches: if the fuel
left is less than that, the run fails with 54000 at the `expand`. Its reference program pays one step per
instruction, about seven per edge. A run's counts include the edges copied (`Stats.edges`, "edges expanded"). (Chapter 19.) A filter or fold
on a column cursor (8.2.15) costs one step and one more per value it looks at, and `col` one more; a filter the
zone map answers looks at none. The counts include the groups a column cursor stood on, the chunks it read, the
filters the zone maps answered and the values looked at (9.4).

### 11.11 SQL/JSON paths
(Chapter 16.) A **path** says which parts of a document a query wants. Its text is ISO SQL's SQL/JSON path
language (ISO/IEC 9075-2, 2016 and later), the subset PostgreSQL 19's `jsonpath` evaluates in the same way
(`jsonpath_exec.c`); it is not RFC 9535's JSONPath. A path is an optional mode, `lax` (the default) or `strict`,
then `$`, the whole document, then steps, each taking the items the steps before it gave and giving new ones, in
order:

```
.name  ."any name"   the member of that name of each object
.*                   the value of every member of each object
[*]                  every element of each array
[i] [i to j] [i, j]  elements by position from 0; i and j are
                     numbers or `last` or `last - n`
? (predicate)        the items for which the predicate is true
```

Inside a predicate, `@` is the item being tested and `$` the document; an operand is `@` or `$` followed by steps,
or a literal (`"text"`, a number, `true`, `false`, `null`). Comparisons are `==`, `!=` (or `<>`), `<`, `<=`, `>`,
`>=`, joined by `&&`, `||` and `!`, and `exists (operand)`. A comparison is true if some pair of items of its two
sides compares true: numbers by value (an int and a float exactly, so 2 < 2.5 and 2 = 2.0), strings by their bytes,
booleans only by `==` and `!=`, `null` equal only to `null`; any other pair is unknown, and so is a side whose
evaluation fails. A filter keeps an item only when its predicate is true (not false, not unknown).

**Lax** mode forgives a document of another shape than the path expects: a member asked of an array is asked of
each element (`$.links.kind` is `$.links[*].kind`), `[*]` and subscripts treat a value that is not an array as an
array of one, a filter tests each element of an array, and a missing member or an out-of-range subscript gives no
item. **Strict** mode makes each of those an error, with PostgreSQL's codes and messages: 2203A (`JSON object does
not contain key "b"`; `jsonpath member accessor can only be applied to an object`), 2203C (`jsonpath wildcard member
accessor can only be applied to an object`), 22039 (`jsonpath array accessor can only be applied to an array`),
22033 (`jsonpath array subscript is out of bounds`). A path that does not parse is 42601 when the statement compiles
(`syntax error in JSON path at position 8: expected an array index`), as are paths over the limits of 3.5. Every path
has a canonical text, the form it is printed and stored in: `lax $."city"` is `$.city`, `strict $.a[0 to last]` is
`strict $.a[0 to last]`. Not in platodb: arithmetic, item methods (`.size()`, `.type()`, `.datetime()`), `like_regex`,
`starts with`, `is unknown` and variables (`PASSING`). `[conf: conformance/vm/json.pasm]` `[conf: sql/json.sql]`

---

## 12. Transactions and isolation

### 12.1 Transaction model
(Chapter 7.) A connection is in one of three states: no transaction, a **read transaction**, or the **write
transaction**. Without `begin`, each operation is a transaction of its own (autocommit). `begin` starts a
transaction whose snapshot is taken at its first read (deferred, as SQLite's `BEGIN`); its first write turns it into
the write transaction. `begin write` takes the writer lock at once (SQLite's `BEGIN IMMEDIATE`). `commit` makes the
write transaction durable (12.4) or ends a read transaction; `rollback` ends either, and the write transaction's
changes vanish: its frames stay in the WAL but are forgotten, and the next transaction writes over them. `begin`
inside a transaction is an error (25001). Savepoints: TODO(ch10). `[conf: platodb-store/tests/txn.rs]`

### 12.2 Snapshots
(Chapter 7.) A read transaction's snapshot is the WAL up to the last commit frame when it begins, its **mark**
(4.8.4), together with the database file. The mark MUST be taken with the gate held and the index up to date, and
the mark's lock byte held until the transaction ends (4.7). Every read in the transaction sees the newest version
of each page before the mark, so all its reads come from one committed state, and no state a later commit made.
The write transaction's reads see the newest committed state plus its own changes.
`[conf: platodb-store/tests/txn.rs]`

### 12.3 Isolation levels
(Chapter 7.) platodb runs every transaction at one level, SERIALIZABLE,
by construction: writes are made by one transaction at a time, holding the writer lock, and a transaction writes
only if its snapshot is the newest commit. A read transaction whose snapshot is older than the newest commit and
that tries to write MUST fail with 40001 ("could not serialize access due to concurrent update") and change
nothing; the program rolls back and runs again. Read-only transactions read one committed snapshot and never fail.
In Adya's terms the histories this allows contain none of G0, G1a, G1b, G1c, G-single, G2-item or G2 (and none of
OTV, PMP or P4 as Hermitage tests them): every history is equivalent to the serial order of the commits, with each
read-only transaction placed at its mark. `[conf: platodb-cli/tests/txn.rs]` (Hermitage, as separate processes.)

| SQLSTATE | condition | message | when |
|---|---|---|---|
| 40001 | serialization_failure | could not serialize access due to concurrent update | a stale snapshot tries to write |
| 55P03 | lock_not_available | database is locked: the writer lock is held elsewhere | the writer lock is taken and the busy timeout ran out |
| 25001 | active_sql_transaction | there is already a transaction in progress | `begin` inside a transaction |

(Chapter 22.) No level is added for the server. `BEGIN ISOLATION LEVEL l` accepts SERIALIZABLE, REPEATABLE READ,
READ COMMITTED and READ UNCOMMITTED and runs at the one level (PostgreSQL runs READ UNCOMMITTED as READ COMMITTED
the same way). Where a PostgreSQL client sees a difference: under READ COMMITTED (PostgreSQL's default) each
statement of a block sees the newest commits, and a write after another transaction's commit succeeds; platodb's
block keeps its first snapshot and such a write fails with 40001, as under PostgreSQL's REPEATABLE READ when the
other transaction changed the same row. platodb fails it also when the other transaction changed another row,
since its snapshot is the database's, not a row's. A block whose first statement writes takes the writer lock
first and so never meets a stale snapshot. `[conf: results/raw/ch22-isolation-mac.txt]`

### 12.4 Durability
(Chapter 6; chapter 8 adds sync modes and what `sync` means on each platform.) A commit returns only after the
`sync` of the WAL that follows the commit frame (4.8.2) has returned without error. A transaction whose commit
returned MUST be present after any later crash of the process; one whose commit did not return MAY be present
(complete) or absent, never partly present. If any write or `sync` fails, the implementation MUST NOT report later
commits on the same open database: what reached the disk is unknown, and only reopening (recovery) can tell.

(Chapter 8.) Durability is promised up to the database's **sync mode**, chosen when it is opened (`full` unless the
program asks otherwise; the CLI reads `PLATODB_SYNC`). The mode decides what `sync` asks of the platform, and so
which crash a returned commit survives:

| mode | Linux, other Unix | macOS, iOS | Windows | WASI | a returned commit survives |
|---|---|---|---|---|---|
| `full` (default) | `fdatasync` | `fcntl(F_FULLFSYNC)` | `FlushFileBuffers` | `fd_datasync` | a power cut, if the device honours flushes |
| `barrier` | `fdatasync` | `fcntl(F_BARRIERFSYNC)` | `FlushFileBuffers` | `fd_datasync` | macOS: a crash of the OS; at a power cut the newest commits may be lost, the file stays consistent if the device keeps the barrier's order |
| `fsync` | `fsync` | `fsync` | `FlushFileBuffers` | `fd_sync` | Linux, Windows: as `full`; macOS: a crash of the OS only, a power cut may lose or reorder writes |
| `off` | none | none | none | none | the death of the process; not a crash of the OS or a power cut |

On macOS, if the file system rejects `F_FULLFSYNC` or `F_BARRIERFSYNC` as unsupported (`ENOTSUP`, `EINVAL`), `fsync`
is used instead; any other error is a failed sync. A database file and its WAL MAY be opened in different modes
by different connections; each connection's commits are durable as far as its own mode says.
`[conf: platodb-store/tests/sync.rs]`

(Chapter 22.) **Group commit.** A connection opened with `group_commit` (a server's sessions) writes its commit frame
under the writer lock as above, releases the lock, and then makes the sync: one sync at a time per process, each
covering every commit frame written to the file before it began, so a connection whose frames an earlier sync
covered makes none. The rule above holds unchanged: a commit returns only after a sync that covers its commit frame.
A commit frame later in the WAL is durable only with every frame before it (4.10 reads the WAL in order), so no
transaction survives a crash without the transactions it read from. A reader in another connection may see a commit
whose sync has not yet returned, as it may without group commit between the commit frame's write and its sync; if
the machine crashes before the sync, that commit is gone and was never reported. A commit that makes the WAL due for
a checkpoint syncs under the lock. `[conf: platodb-server/tests/wire.rs]`

(Chapter 20.) In a browser the modes `full`, `barrier` and `fsync` are all the `flush()` of the file's synchronous
access handle (13.1.4), and `off` is none: a page cannot ask for more than `flush()`. What `flush()` does below is
the browser's: Chromium calls `fdatasync` on Linux and `fcntl(F_BARRIERFSYNC)` on macOS, WebKit and Firefox `fsync`
(research/facts.md, 7a; Firefox's chain partly inferred). A returned commit survives the death of the tab, the
worker and the browser's processes; whether it survives a power cut depends on that call. In the IndexedDB fallback
(13.1.4) a commit is durable once the request's IndexedDB transaction has completed.

### 12.5 Concurrency across processes and tabs
(Chapter 7; chapter 20 adds the browser.) Connections share a database through the locks of 4.7 alone: no shared
memory, no server. Readers never wait for the writer and the writer never waits for readers; the only waits are
for the writer lock, and briefly for the gate. A connection that needs the writer lock tries until its **busy
timeout** has passed (0, the default, means one try) and then fails with 55P03; the gate is waited for at least 2
seconds whatever the timeout, since it is held only for a scan. A process that dies holds no locks: the operating
system releases them when it closes the process's files, and the next connection's scan ignores the dead writer's
uncommitted frames (4.10). Targets without file locks (WASI) serve one connection per file. (Chapter 22.) Connections
of one process (a server's sessions, 13.7) are separate connections with their own handles, locks, pools and
snapshots; a release of the writer lock wakes the process's other connections that wait for it at once, instead of
at their next try.

(Chapter 20.) In a browser, one connection serves every tab of the site. Each tab's worker asks for the Web Lock
named `platodb:` and the database's name, in exclusive mode, and holds it until the worker ends. The worker that
holds it is the **leader**: it alone opens the database's files (13.1.4) and runs every request, its own tab's and
those the other tabs' workers send it over a BroadcastChannel of the same name; the others are **followers**. When
the leader's tab closes, the browser releases its lock and its handles, the next worker in line is granted the
lock, opens the files and recovers (4.10), announces itself, and followers send it again the requests no leader
answered. A request that the old leader ran but did not answer before it ended MAY run twice; requests that must not
should carry their own key. A worker that opens the files without the lock is refused by the browser while the
leader holds them (an access handle is exclusive per file).

### 12.6 Cross-model transactions
(Chapter 18.) Tables, collections, graphs and key-value spaces are keyspaces of one file (5.1 to 5.6), read and
written through cursors of one kind; a transaction is the program's, not a model's. So the rules of 12.1 to 12.5
hold across models with nothing added:

- **One snapshot.** A program's reads, of any keyspaces, come from the snapshot its transaction took (12.2). A
  statement that joins a table, walks a graph and reads documents (13.4.6) sees one committed state of all of them,
  however long it runs and whatever other connections commit in the meantime, including while the statement waits
  between two rows (13.3).
- **All or nothing.** A program's writes, to any keyspaces (a table's rows and its indexes, a graph's edges and its
  adjacency keyspaces, a collection's documents and path indexes, key-value pairs), are committed by one commit
  frame (4.8.2) or not at all. Requests of several front ends become one program, and so one transaction, by
  linking (13.4.7). After any crash, every transaction whose commit returned is present with all of its writes, and
  any other is absent or present whole (12.4).
- **Two requests, two snapshots.** Requests prepared and run as separate statements are separate transactions,
  each with its own snapshot, unless they are linked (13.4.7) or run in one transaction block (12.7): what one
  reads may be older than what the next reads.

`[conf: kv/txn.kv]` `[conf: platodb/tests/crossmodel.rs]` `[conf: platodb debug xcrash]`

### 12.7 Transaction blocks
(Chapter 22.) A **transaction block** puts several statements, prepared and run one after another, possibly with a
client's round trips between them, in one transaction. `BEGIN` (also `BEGIN TRANSACTION|WORK`, `START TRANSACTION`,
each with an optional `ISOLATION LEVEL`, 12.3) opens it; `COMMIT` (or `END`) commits it; `ROLLBACK` (or `ABORT`)
drops it. Inside it each statement's program begins and commits as before, but the connection holds the commit:
the transaction stays open, the first statement's snapshot (or its writer lock) serves every later one, and the
block's writes reach the WAL as one commit at `COMMIT` (12.4), or not at all. DDL in a block is part of it.

- **Errors.** A statement that fails in a block rolls the whole block back and leaves it **failed**: every statement
  but `COMMIT` and `ROLLBACK` then fails with 25P02 (`current transaction is aborted, commands ignored until end of
  transaction block`) and does nothing; `COMMIT` of a failed block rolls back and answers `ROLLBACK`. This is
  PostgreSQL's rule; SQLite instead keeps the block open and undoes only the failed statement.
- **Warnings.** `BEGIN` in a block, and `COMMIT` or `ROLLBACK` outside one, change nothing and leave a warning
  (`there is already a transaction in progress`, `there is no transaction in progress`), which `take_notices()`
  (13.3) returns with the prefix `WARNING: ` and a server sends as a NoticeResponse with SQLSTATE 25001 or 25P01.
- **What a block does not do.** The layout policy (13.4.8) does not build or drop a copy while a block is open. A
  statement left in the middle of its run in a block is dropped without rolling the block back. A connection that
  closes in a block rolls it back.

| SQLSTATE | condition | message | when |
|---|---|---|---|
| 25P02 | in_failed_sql_transaction | current transaction is aborted, commands ignored until end of transaction block | a statement in a failed block |
| 25001 | active_sql_transaction | there is already a transaction in progress | `BEGIN` in a block (a warning) |
| 25P01 | no_active_sql_transaction | there is no transaction in progress | `COMMIT`, `ROLLBACK` outside a block (a warning) |

`[conf: sql/blocks.sql]`

---

## 13. The host interface

### 13.1 The VFS
(Chapter 4; chapter 7 adds locks, chapter 8 the meaning of `sync` per platform, chapter 20 the OPFS backend.) The
VFS is everything the store asks of the place a database lives. A file handle offers:

```
read_at(buf, offset)   fill buf from offset; a short read is an error
write_at(buf, offset)  write all of buf at offset, growing the file
size()                 the file's length in bytes
set_size(n)            truncate or extend the file to n bytes
sync(mode)             make what was written durable, as the sync
                       mode asks (12.4)
try_lock(off, n, kind) lock n bytes from off, shared or exclusive,
                       without waiting: yes, or no if another handle
                       holds a conflicting lock (chapter 7)
unlock(off, n)         release exactly a range locked before
open(path, create)     open a file; with create, make a new one and
                       fail if it exists
sync_dir(path, mode)   make the directory entry of a file just
                       created there durable (chapter 8)
```

Offsets are absolute: no operation moves a cursor another operation depends on. Implementations in chapter 4:
native (`pread`/`pwrite` on Unix; `seek_read`/`seek_write` repeated until the buffer is done on Windows; seek then
read under a lock on targets with neither, such as wasm32-wasip2), in-memory, and fault-injecting (fails writes
after a count, flips a bit in what a read returns). (Chapter 20.) The browser's, on the Origin Private File System,
13.1.4.

#### 13.1.4 The browser
(Chapter 20.) platodb built for `wasm32-unknown-unknown` has no file system of its own. Its files are those of the
Origin Private File System (OPFS) that the worker running the module (12.5) opened before the database, one
`FileSystemSyncAccessHandle` per file (the database file and its WAL): `createSyncAccessHandle` is asynchronous,
every call on the handle afterwards is synchronous, so all of 13.1 is served by synchronous calls. The module
imports, from the module `platodb`:

```
file_open(name_ptr, name_len) -> i32     the number of a file the worker
                                         opened, or -1
file_read(file, ptr, len, at: f64) -> i32   fill len bytes at ptr from
                                         offset at: 0, or -1
file_write(file, ptr, len, at: f64) -> i32  write len bytes: 0, or -1
file_size(file) -> f64                   the size, or -1
file_truncate(file, len: f64) -> i32     set_size: 0, or -1
file_flush(file) -> i32                  the handle's flush(): 0, or -1
last_error(ptr, cap) -> u32              the message of the last -1
host_now() -> f64, host_random() -> u32  the host (13.2.3)
host_log(ptr, len)                       a line for the console
```

A read that returns fewer bytes than asked is an error, as in 13.1. A file the worker opened that is empty does not
exist as far as `open` is concerned, and `open(path, create)` of it succeeds: creating a file cannot be done
synchronously, so the worker creates both files before the database opens. There are no byte-range locks: one
worker owns the files (12.5). The module exports `pdb_buffer(n)`, which makes room for n bytes in a buffer of its
memory and returns its address, and `pdb_request(n)`, which runs the request in the first n bytes of the buffer
(UTF-8 text: a verb on the first line, `open NAME [sync=MODE] [frames=N] [now=ts:N] [seed=N]`, `sql [pages]`,
`kv WORDS...`, `txn`, `check` or `close`, then the request's text) and leaves the answer there, returning its
length: `0` or `1` (failed) on the first line, then what the command line prints for the same request.

Where `navigator.storage.getDirectory()` fails (a browser without OPFS, or a private window that has none), or the
page asks for it, the files live in the worker's memory with the same five calls, and after each request the worker
stores the 4 KiB blocks the request changed and each file's size in one IndexedDB transaction, and answers only when
it has completed. A request ends between transactions, so IndexedDB always holds a state some commit left.

#### 13.1.3 Durability and failed syncs
(Chapter 8.) A write is durable only after a `sync` of its file has returned without error, and a new file's name
only after a `sync_dir` of its directory: fsync(2) says that syncing a file "does not necessarily ensure that the
entry in the directory containing the file has also reached disk". A store that creates a database file or a WAL
MUST call `sync_dir` before it reports a commit that depends on the file. Implementations: `fsync` (or, on macOS,
the mode's call) on the directory opened read-only on Unix; nothing on Windows, as in SQLite, whose Windows VFS
ignores its own directory-sync flag (`winDelete`, "Not used on win32"); nothing on WASI.

A `sync` that fails MUST be reported to the caller as error 58030 (`could not sync the WAL: ...`) and MUST NOT be
retried: on Linux a failed writeback leaves the pages marked clean, so a second `sync` returns success without
writing them (PostgreSQL 11.2 panics instead of retrying for the same reason). After any failed write or sync the
connection refuses every further operation (`Broken`) and only a new connection, which recovers (4.10), goes on.
Another connection that was already open in another process is not told; programs SHOULD treat 58030 as fatal for
every connection to the database, as PostgreSQL does for the whole server.

#### 13.1.2 Locks
(Chapter 7.) A lock belongs to the file handle that took it, not to the process: two connections in one process
MUST exclude each other as two processes do, and closing one handle MUST NOT release another handle's locks. Locks
may cover bytes past the end of the file. Implementations: open file description locks on Linux and macOS
(`fcntl` with `F_OFD_SETLK`; classic POSIX record locks belong to the process and are released when any of its
descriptors for the file is closed); `LockFileEx` with `LOCKFILE_FAIL_IMMEDIATELY` and `UnlockFileEx` on Windows
(locks per handle, mandatory, so the region of 4.7 lies past any data); none on WASI and in memory (one connection
per file). `[conf: platodb-store/tests/txn.rs]`

#### 13.1.1 Page I/O and the page cache
The store reads and writes the database file only in whole pages at offsets `number * 4096`. An implementation MAY
keep any number of pages in memory, with any replacement policy. Then:

- It MUST verify the CRC32C (4.3) of every page it reads from the file, before any other code sees the page, and
  report a mismatch with the page number. `[conf: platodb-store/tests/pool.rs]`
- It MUST store a page's CRC32C in the page each time it writes the page to the file.
- It MUST NOT write a changed page to the database file before the WAL frame that holds the change is durable
  (the write-back rule). From chapter 6 on, a changed page leaves the pool only for the WAL, whether at commit or
  when the pool evicts it during a transaction (a steal); only a checkpoint (4.9) writes the database file, and
  only from committed, synced frames.
- No result a program can see may depend on the size of the cache or the replacement policy; only the number of
  reads and writes may.

### 13.2 Clock and randomness
(Chapter 10.) The host is everything outside the machine. A run may ask it two things, each at most once.

13.2.1 **The clock.** At the run's first `now` the host gives the time in microseconds since
1970-01-01T00:00:00Z. Every `now` of the run returns that value, so a run sees one moment (PostgreSQL's `now()` is
likewise fixed for a transaction).

13.2.2 **Random numbers.** At the run's first `random` the host gives a 64-bit seed. Each `random` returns the
next output of SplitMix64 from that state, as an `int` (the u64's two's complement):

```
state  = state + 0x9e3779b97f4a7c15            (mod 2^64)
z      = state
z      = (z XOR (z >> 30)) * 0xbf58476d1ce4e5b9 (mod 2^64)
z      = (z XOR (z >> 27)) * 0x94d049bb133111eb (mod 2^64)
result = z XOR (z >> 31)
```

Seed 10 gives 614480483733483466, -4900061146013839802, 2416021196092754493. SplitMix64 is not a cryptographic
generator: a value that must not be guessed comes from the host as an argument.

13.2.3 **Hosts.** The CLI's host reads the system clock and takes a seed from the operating system's random source,
unless PLATODB_NOW (a timestamp literal) and PLATODB_SEED (a number) are set. The conformance suite's host answers
`ts:1796169600000000` (2026-12-02T00:00:00Z) and seed 10. `[conf: conformance/vm/host.pasm]` (Chapter 11.) The host
also sets each run's fuel (11.1), once, before the first step: the CLI gives 100,000,000 unless PLATODB_FUEL (a
number) is set, the conformance suite 100,000. (Chapter 20.) The browser's host takes the time from `Date.now()`
(milliseconds, times 1,000) and the seed from two calls of `crypto.getRandomValues`, unless `open` fixed them
(`now=`, `seed=`), and gives 100,000,000 steps of fuel. No other part of platodb may read a clock: on
`wasm32-unknown-unknown`, `std::time::Instant::now()` panics. Waiting for a lock (12.5) reads the clock only after a
first try has failed, which a target without locks never sees.

13.2.4 **Sort memory and scratch files.** (Chapter 14.) The host gives each run its sort memory (11.10), 4 MiB
unless it says otherwise, and scratch files for sorters that spill (chapter 15: and for hash tables, 11.10, with the
same memory each): files that need no name, no sync and no
locks, read and written at offsets like the database file (13.1). The default host's scratch files are in memory; a
database opened on the operating system's files (`Database::open`, `open_os`) puts them beside the database file,
named after it with `-sort` and a number, and removes each when its sorter is dropped. The CLI takes the sort memory
from PLATODB_SORT_MEM (bytes) if set. The conformance suite's host gives 4,096 bytes, so that the suite's sorts of
more than a few dozen pairs spill and the merge is tested on every build.

### 13.3 The embedding API
(Chapter 12.) The Rust crate `platodb` has two objects, after SQLite's: a **database** (`Database`) and a
**statement** (`Statement`), a verified program with its arguments. Their methods:

- `open(path)`, or `open_with(vfs, path, options, host)`: a database on a file, with its host (13.1, 13.2).
- `prepare(source)`: compiles a request (13.4), or loads platodb assembly or a stored program (5.8), and verifies
  it (10); a rejection is an error with 10.7's code and message.
- `bind(i, value)`, `bind_all(values)`: the arguments; a value of the wrong type fails with 42804 when the run
  starts (2.2).
- `step()`: true while there is a row to read. (Chapter 13.) Each `step` runs the program from where it stopped to
  its next `emit` and stops there (2.7); the run's registers, cursors and transaction wait in the statement until
  the next `step`. A run that fails has handed out the rows it emitted; the `step` that reaches the error returns
  it. `column(i)` and `row()` read the current row; `stats()` gives the run's counts so far, final once it ended;
  `columns()` the results (6.6), names and types, before any `step`.
- `reset()` lets the statement run again with new arguments; `finalize()` drops it. Either one, in the middle of a
  run, abandons it: its transaction rolls back. A statement dropped in the middle is rolled back by the next call on
  its database.
- (Chapter 13.) One run at a time: while a statement is in the middle of its run, every other statement's `prepare`
  and `step` and every host operation of its database fail with 25001 (`another statement is in the middle of its
  run: step it to its end or reset it`). (Chapter 22.) The rule stays: a server (13.7) gives each session its own
  database object, so statements of different sessions run at the same time on separate connections, each in its
  own snapshot.
- `exec(source, args, each_row)`: prepare, bind, step to the end, finalize, in one call.
- (Chapter 18.) `prepare_transaction(sources)`: several requests, of any front ends, compiled each as `prepare`
  would, linked into one program (13.4.7) and verified as a whole; the statement runs them in order in one
  transaction. Its parameters are the parts' parameters, in order. A part that is a host operation (`CREATE`,
  `DROP`, `ANALYZE`, `EXPLAIN`) is 0A000.
- `close()`: closes the file (13.1).

Host operations that are not programs: `create_keyspace(name, key types, value types)`, `drop_keyspace(name)`,
`keyspaces()` (5.1), `store_program(asm)` (5.8), `explain(source)` (platodb assembly of the program, 7). Errors
carry the SQLSTATE of the store, the VM or the verifier (A.1), or none for a misuse of the API. (Chapter 13.)
`create_table(table)` (5.2), which `CREATE TABLE` runs. (Chapter 14.) `create_index(index)` and `drop_all(names)`,
which `CREATE INDEX`, `DROP INDEX` and `DROP TABLE` run (5.3); `check_indexes()`, one line per index (5.3);
`set_sort_memory(bytes)` (11.10); `set_reference_intrinsics(on)` (9.1); `page_fetches()`, the pages fetched from the
buffer pool so far. Each operation that changes the schema adds one to the database's **schema version**; a
statement prepared under an older version compiles again before its next run, so it sees an index made after it was
prepared. The version is the connection's own. (Chapter 15.) `analyze(tables)` runs `ANALYZE` (13.4.3), and
`set_join_methods(hash, nested, index)` lets the planner use, or not, each join method (13.4.3; all three by
default); both add one to the schema version, so prepared statements are planned again. The CLI reads
PLATODB_DISABLE (`hash`, `nested`, `index`, comma separated). (Chapter 23.) `set_sort_methods(hash_agg, top_n)`
lets the planner use, or not, group tables and top-N sorters (13.4.2; both by default), and
`set_always_group_tables(on)`, for tests, gives every GROUP BY a group table whatever the groups expected; both
add one to the schema version. PLATODB_DISABLE takes `hashagg` and `topn` too. A run's counts (`Stats`) add
`grouped`, `group_probes`, `groups_made` (2.3.5), `sort_dropped` (2.3.1), and `compiled` and `entries` (13.6).
(Chapter 20.) In a browser every tab's requests run on
the leader's one connection (12.5), so a schema change from any tab is that connection's own. (Chapter 22.) Another
connection's schema change (a server's other session, another process) is caught without a cookie in the file:
before a program runs, its transaction is opened (read or write, as its `begin` asks) and the catalog read in it is
reduced to a digest (CRC32C over every keyspace's name, key and value types and definition, not its root); a SQL
statement whose digest at compile time differs compiles again, in that transaction, before its program begins. The
pages this check reads are not counted in `page_fetches()`. If the transaction cannot be opened there (the writer
lock is busy, the snapshot is stale), the program's `begin` meets the same error at its instruction. `block()` says
whether a transaction block is open (12.7), `transaction(BEGIN|COMMIT|ROLLBACK)` runs one of its statements, and
`wal_stats()` returns the connection's WAL counts (frames, commits, syncs, and the commits another connection's sync
made durable). A run's `Stats` add `written`, the changes
made through the program's first write cursor: for `INSERT`, `UPDATE` and `DELETE`, the table's rows written. (Chapter
21.) The C ABI is 13.3.1. (Chapter 19.) `set_column_scans(on)` lets
the planner read column copies, or not (13.4.8; on by default); `set_layout_policy(on)` turns the policy of 13.4.8
on or off (on by default); `set_default_columnar(on)` makes every table created from then on `auto` with a copy;
`take_notices()` returns what the policy did since the last call, one line per build or drop;
`policy_page_fetches()` the pages the policy's builds and drops fetched, which `page_fetches()` includes. The CLI
reads PLATODB_COLUMNS=off (no copy read, no policy) and prints the notices before a statement's output; `platodb
columns FILE TABLE` prints a copy's groups, pages and bytes, and each column's encodings.

#### 13.3.1 The C ABI
(Chapter 21.) The crate `platodb` built with the feature `capi` as a C library (`cargo rustc -p platodb --features
capi --lib --crate-type cdylib,staticlib`) exports the functions of `platodb/include/platodb.h`, which cbindgen
0.29.4 writes from `platodb/src/capi.rs`. They follow 13.3 one for one, with SQLite's names and numbers:

```
pdb_open(path, &db)           pdb_prepare(db, sql, &st)    pdb_step(st)
pdb_close(db)                 pdb_bind_null|bool|int64|    pdb_column_count|name|
pdb_errmsg(db), pdb_sqlstate    double|timestamp|text|       type|int64|double|
pdb_exec(db, sql)               blob(st, i, ...)             text|blob(st, i, ...)
pdb_transaction(db, text, &n) pdb_reset(st), pdb_finalize  pdb_changes(st)
pdb_export(path, out)         pdb_import(path, from)       pdb_version, pdb_abi_version
```

- Return codes: PDB_OK 0, PDB_ERROR 1, PDB_BUSY 5, PDB_MISUSE 21, PDB_ROW 100, PDB_DONE 101. A failure's message
  and SQLSTATE (empty if it has none) are kept per database for `pdb_errmsg(db)` and `pdb_sqlstate(db)`, and per
  thread, for the calls without a database (`pdb_open`, `pdb_export`, `pdb_import`), for `pdb_errmsg(NULL)`. The
  message is the one 2.8 and 4.13 print.
- Parameters count from 1 (`$1`, `?1`), columns from 0. Column types are PDB_NULL 0, PDB_BOOL 1, PDB_INT 2,
  PDB_FLOAT 3, PDB_TEXT 4, PDB_BYTES 5, PDB_TIMESTAMP 6, PDB_JSON 7. `pdb_column_text` gives any value as text: text
  as it is, a document as its JSON text, a timestamp as `YYYY-MM-DD HH:MM:SS[.ffffff]` (the input form of 11.6;
  `ts:N` outside the years 0 to 9999), bytes as `\x` and hex, other values as their literals (7.1); NULL for NULL.
  The shell's `list`, `csv`, `table` and `line` modes print the same text.
- `pdb_close` MUST fail with PDB_BUSY, and free nothing, while a statement of the database is not finalized. Text
  that a column function returns lives until the statement's next `pdb_step`, `pdb_reset` or `pdb_finalize`.
- A database and its statements are used by one thread at a time; the library takes no lock.
- No panic crosses the ABI: a panic inside a call (a bug) returns PDB_ERROR with SQLSTATE XX000.
- `pdb_transaction` runs the text form of 13.4.7 (one request a line) as one transaction.
- `pdb_abi_version()` is PDB_ABI_VERSION, 1, raised by any change to a function's signature or meaning; a binding
  MUST refuse a library whose ABI version is not the one it was written for (the Python binding raises
  ImportError).

`[conf: platodb/src/capi.rs]` (open, prepare, bind, step, column, the PDB_BUSY rule, a 42P01 failure, failures
without a database.)

### 13.4 Front ends
(Chapter 12.) A **front end** turns a request in its own language into a program of section 6, which the VM loads
(6.7), verifies (10) and runs like any other: there is no second interpreter and no second set of rules. A front end
hands the VM a `Program`, the same value the loader makes from bytes; `platodb explain` prints it in platodb
assembly (7), and loading its encoding gives it back unchanged (6.7). The key-value front end (5.4) has one internal
form for its requests (`KvOp`), which a Rust builder (`Kv::get("sessions")`, `Kv::scan(..).prefix(1)`) and a text
form (`get sessions 'Qa'`) both produce; the same request from either gives the same bytes. It reads each keyspace's
schema from the catalog (5.1) to type the program's registers and parameters, so a value of the wrong type is caught
before the program's first instruction. A `scan` with a `limit` compiles to a counted loop (8.2.1), so the verifier
proves a bound for it (10.6).

13.4.1 **SQL.** (Chapter 13.) `prepare` takes one SQL statement: `CREATE TABLE`, `INSERT ... VALUES`, `SELECT`
on at most one table, or `EXPLAIN` of one of them. (Chapter 14 adds `CREATE [UNIQUE] INDEX`, `DROP TABLE`, `DROP
INDEX`, `UPDATE`, `DELETE` and `INSERT ... SELECT`, and to `SELECT` the clauses below.) It is compiled in four steps: a lexer cuts the text into tokens;
a recursive-descent parser builds a tree, with expressions parsed by binding power (Pratt) after PostgreSQL's
precedence table, from loosest: `OR`, `AND`, `NOT`, `IS`, comparisons (which do not chain: `a < b < c` is 42601),
`+ -`, `* / %`, unary `-`, `::`; the binder resolves names and types every expression; the generator writes the
program. Words that are not quoted are folded to lower case; `"Quoted"` names are kept as written.

- Types: `int` (`integer`, `bigint`, `smallint`, `int8`), `float` (`double precision`, `float8`, `real`), `text`
  (`varchar`), `bool` (`boolean`), `bytes` (`bytea`, `blob`), `timestamp`. Others are 42704.
- Names: a column is the table's, by its name or as `t.name`, where `t` is the table's alias if it has one, else its
  name (PostgreSQL's 42P01 messages when `t` is neither). A missing table is 42P01, a keyspace without a definition
  42809, a missing column 42703.
- Types of expressions: a column, a number, `TRUE`, `X'00ff'`, `TIMESTAMP '...'` and a cast have their own type. A
  string literal, NULL and a parameter `$n` (or `?`, numbered in order) take the type their place needs: the other
  side of a comparison or of arithmetic, the column an `INSERT` writes, `bool` in `WHERE`, `AND`, `OR` and `NOT`,
  `text` as a `SELECT` item with nothing else to go on; a parameter keeps the type its first use gave it, and one
  with none is 42P18. A string literal is read at compile time as its type's input: integers in decimal (22P02,
  or 22003 out of range), floats with `nan`, `inf`, `infinity`, booleans `t`, `true`, `yes`, `on`, `1` and their
  opposites, bytes from `\x` and hex digits or else the text's UTF-8, timestamps as `YYYY-MM-DD[ HH:MM[:SS[.f]]]`
  or with `T` (22007; 22008 for a field out of range). The only implicit conversion is `int` to `float`, when one
  side of an operator is a float. Other mixes are 42883 (`operator does not exist: text = int`); a non-bool in a
  logical place is 42804; an `INSERT` value of the wrong type is 42804 (`column "joined" is of type timestamp but
  expression is of type int`). A cast of a constant is computed when compiling, by the rules of 11.6.
- Functions: `length(text or bytes)`, `now()`. Others are 42883 (`function strlen(text) does not exist`).
- `SELECT items [FROM table [[AS] alias]] [WHERE condition]`. The results (6.6) are the items, `*` being every
  column in order; a result is named by its alias, its column's name, its function's name, its cast's type name, or
  `?column?`. With a table the program is a read transaction; when `WHERE` gives every primary key column as `col
  = expr` (joined by `AND`, the expression reading no column, of the column's type) it is one `seek_eq` and no loop,
  so it needs no fuel bound; otherwise it walks the table, testing each part of the condition joined by `AND` with
  its own `jump_if_not`. Without a table it is one row and no transaction.
- `INSERT INTO table [(columns)] VALUES (row), ...` writes every row in one write transaction with `insert`, so a
  key that exists fails the statement (23505) and writes nothing. Columns not given are NULL; without a column
  list the values fill the first columns. Errors: 42601 for more values than columns or rows of different lengths,
  42703 and 42701 for the column list.
- `CREATE TABLE name (col type [PRIMARY KEY], ... [, PRIMARY KEY (cols)])` compiles to a host operation, not a
  program (5.2): 42P07 if the name is taken (checked at `prepare` and again when it runs), 42701, 42P16 (no primary
  key, or two), 42703 (a key column that is not a column).
- `EXPLAIN statement` compiles and verifies the statement and returns its program's assembly (7), one line per
  row, without running it.

An error has a SQLSTATE, PostgreSQL's message where PostgreSQL has the same error, and the byte offset in the
statement of the token it is about; the CLI and the suite print it as psql does, the line and a caret under that
token. Syntax errors are 42601 `syntax error at or near "users"` or `at end of input`. `[conf: sql/*.sql]`

13.4.2 **SQL, chapter 14.** The statements and clauses chapter 14 adds, and the programs they compile to.

- **Access paths.** A statement on one table reads it in one of three ways, chosen by fixed rules (no statistics):
  when `WHERE` gives every primary key column as `col = expr`, one `seek_eq`; otherwise the longest prefix of the
  primary key or of an index whose every column is given by `col = expr` (on a tie: the primary key, then an index
  that holds every column the statement reads, then the first by name; a `float` column never starts a prefix,
  since `=` on floats is not equality of keys); otherwise the whole table. A prefix is a range: `make_key` of the
  given values, `seek_ge`, and on each key a `starts_with` test that ends the loop (3.2.6). Through an index, each
  entry finds its row with `index_seek` (9.2), unless the index holds every column the statement reads (a
  **covering** index), when the values come from the entry's key with `key_column` and the table is not read.
  (Chapter 24.) A `float` column that is not part of the table's primary key is never taken from an index key: a
  key holds -0.0 as 0.0 (3.2.3) while the row keeps the sign (2.1.4), so such a column makes the index not
  covering. The
  parts of `WHERE` the access path does not settle are tested on each row. Chapter 15 replaces these rules with a
  planner (13.4.3).
- **Expressions.** `a || b` (text or bytes; a non-text operand of `||` with a text one is cast to text, as in
  PostgreSQL), `a [NOT] LIKE b` (11.7), `a [NOT] BETWEEN b AND c` (`a >= b AND a <= c`), `a [NOT] IN (list)` (`a =
  x OR a = y ...`, so a NULL in the list gives NULL, not false). A cast from a text value is a run-time `cast`
  (11.6). Precedence, from loosest: `OR`, `AND`, `NOT`, `IS`, comparisons, `BETWEEN`/`IN`/`LIKE`, `||`, `+ -`, ...
  `IN (SELECT ...)` is 0A000 (`subqueries are not supported in platodb`). (Chapter 24.) They stay so; 14.7 counts
  the sqllogictest queries that need them.
- **Constraints.** `NOT NULL` (5.2) compiles to a `jump_if_null` to a `fail` (8.2.1) for each value that may be
  NULL, before anything is written; a value known not to be NULL (a non-NULL constant) gets no test. A primary key
  or unique index is enforced by `insert`'s own 23505, so a check is made per row, at the moment the row is
  written, as PostgreSQL does for a constraint that is not deferrable: `UPDATE t SET id = id + 1` on keys 1, 2, 3
  fails when 1 becomes 2. The message names the table or index and the key: `duplicate key value violates unique
  constraint "accounts_email": key ('ada@example.org') already exists`.
- **`INSERT ... SELECT`** writes the query's rows; when the query reads the table it writes, its rows are first
  put in a sorter, numbered in order, so the statement never reads its own writes.
- **`UPDATE t SET col = expr, ... [WHERE ...]`** reads each row by the access path, computes every new value from the
  old row, checks NOT NULL, deletes the old entries of each index whose columns change, writes the row (`put`, or
  for a new key `delete` and `insert`), and inserts the new entries. When the statement changes the primary key, or
  a column of the index it reads through, it first collects the keys of the rows to change in a sorter and then
  changes them, so it never meets a row it has changed already (the **Halloween problem**). 42703 for an unknown
  column, 42601 for a column set twice, 42804 for a value of the wrong type.
- **`DELETE FROM t [WHERE ...]`** deletes each row the access path and the condition find, and its entries in every
  index.
- **`ORDER BY expr [ASC|DESC] [NULLS FIRST|LAST], ...`** puts each row in a sorter (2.3.1) under a key with two parts
  per term: a `bool` that places NULLs (last when ascending, first when descending, unless said otherwise:
  PostgreSQL's default) and the value, descending terms through `desc_key`; the row's output values are the pair's
  value. Ties keep the order of the scan. A term may be an output column's position (`ORDER BY 2`, 42P10 if there is
  none) or its alias. **`LIMIT n` and `OFFSET m`** (int expressions with no columns, parameters allowed) count rows
  as they are emitted; a negative one fails with 2201W or 2201X when the run reaches it. (Chapter 23.) With
  `LIMIT n` and an optional `OFFSET m` that are both constants, n + m from 1 to 10,000, the sorter is a top-N sorter
  of n + m pairs (2.3.1): the same rows, in the same order, with at most n + m pairs kept; `EXPLAIN QUERY PLAN` says
  `then order by, the first 3 in a top-N sorter`. A parameter as LIMIT keeps the plain sorter.
  `[conf: sql/groups.sql]`
- **`GROUP BY expr, ...` and aggregates.** `count(*)`, `count(x)`, `sum`, `avg`, `min`, `max` (sum of `int` is
  `int`, 22003 on overflow; `avg` is `float`; sum and avg of no rows are NULL, count 0; aggregates skip NULLs). With
  `GROUP BY`, rows go into a sorter by the group's values, and the program walks it in order, finishing a group
  when the key changes (`is_distinct` on the key bytes): a **sort-based** aggregate. Without `GROUP BY`, aggregates
  make one row of the whole input. `HAVING` filters groups. A selected column that is neither grouped nor in an
  aggregate is 42803, as is an aggregate in `WHERE` or one inside another. (Chapter 24.) An integer constant in
  `GROUP BY` is a position in the select list, as in `ORDER BY` and in PostgreSQL and SQLite: `GROUP BY 1` groups by
  the first item (42P10 if there is none, 42803 if it is an aggregate, 0A000 after `SELECT *`); any other constant
  is 42601 (`non-integer constant in GROUP BY`). (Chapter 23.) **Hash aggregation:**
  when the groups the planner expects, times what one costs, fit in query memory, the groups go into a group table
  (2.3.5) instead: each row's key (`make_key` of the group's values) makes its group current with `group`; a new
  group takes its values from that row and starts its aggregates as the sort-based plan does; then each aggregate
  takes the row's argument; after the scan, `first` and `next` walk the groups in key order and finish each. The
  groups expected are the product of each grouping column's distinct values from `ANALYZE` (200 for an expression
  or a column without statistics), at most the rows expected; a group costs 64 bytes, 16 a grouping value for its
  key and 32 a register it keeps. Both plans give the same rows in the same order with the same bits: groups in key
  order, a group's values from its first row, its rows aggregated in the order of the scan. `EXPLAIN QUERY PLAN`
  says `then group by, in a group table (est 6 groups)` or `then group by, in a sorter`.
  `[conf: sql/groups.sql]` `[conf: platodb-conformance/tests/suite.rs]` (every SQL case both ways)
- **`EXPLAIN`** of `CREATE INDEX` describes the host operation; of the others, prints the program, with each
  intrinsic expanded when the database runs reference programs (9.1).

13.4.3 **SQL, chapter 15: joins, statistics and the planner.**

- **Joins.** `FROM` takes a list of tables, each `table [[AS] alias]`, after the first joined by `,`, `CROSS JOIN`
  or `[INNER] JOIN ... ON condition`. All are inner joins: a row of the result is one row of each table for which
  the `ON` conditions and `WHERE` hold, so `ON` is `WHERE` by another name and is conjoined with it (42804
  `argument of JOIN/ON must be type bool, not type int`; 42803 for an aggregate in it). A column name that two
  tables have must be qualified (42702 `column reference "id" is ambiguous`); a table with an alias is known only
  by it (42P01 `invalid reference to FROM-clause entry for table "users"`); two tables may not be called the same
  (42712 `table name "u" specified more than once`); at most 64 tables (54000 `at most 64 tables in a join`,
  SQLite's limit). `LEFT`, `RIGHT`, `FULL` and `NATURAL` joins and `USING` are 0A000 (`LEFT JOIN is not supported
  in platodb`). `SELECT *` is every column of every table, in `FROM`'s order. A type name `varchar(n)` is accepted
  and its length not checked. `[conf: sql/join.sql]`
- **Statistics.** `ANALYZE [table]` is a host operation (5.2) that reads every row of the table, or of every table,
  and replaces the table's rows in `platodb_stat (tbl text, col text, rows int, nulls int, distinct_values int,
  width int, common_values text, common_counts text, histogram text, PRIMARY KEY (tbl, col))`, made by the first
  `ANALYZE`, in one write transaction. Per column: the table's rows, the NULLs, the distinct values (by their key
  bytes, 3.2), the average width of a value's key bytes, the **most common values** (at most 10: those held by more
  than one row and by more than 5/4 of the average rows per value, most common first, ties in key order) with their
  counts, and the bounds of an equal-depth **histogram** of the other values: b + 1 values, b = min(10, distinct
  others - 1), the i-th the value at position i(m - 1)/b of the m other values in key order. Value lists are
  text, each value as platodb prints it (7.1), separated by `, `. A table without a row in `platodb_stat` has no
  statistics; a row that does not read back is ignored. `ANALYZE` adds one to the schema version (13.3).
  `[conf: sql/analyze.sql]`
- **Selectivity.** Each condition of `WHERE` and `ON` (split at `AND`) keeps an estimated fraction of the rows.
  With statistics: `col = v` is v's count over the rows if v is a most common value, else the rows the common
  values leave shared among the other distinct values; `col < v` the common values below v plus the share of the
  histogram below v, interpolated linearly inside a bucket for numbers and taken as half a bucket otherwise; a
  lower and an upper bound on one column make one range, sel(lo) + sel(hi) - 1; `IS NULL` the NULLs. Without
  statistics, PostgreSQL's defaults (`selfuncs.h`): `=` 1/d, d the rows for a column that alone is the primary key
  or a unique index and min(200, rows) otherwise; `<` 1/3; a range 0.005; anything else 0.005; a table has 1,000
  rows. `col1 = col2` across tables keeps 1/max(d1, d2) (Selinger et al., 1979). `AND` multiplies, `OR` is x + y -
  xy, `NOT` 1 - x.
- **Costs.** In page fetches, the unit `Stats` counts: a row of a table read in key order costs 3 (`next`, `key`,
  `value`), an entry of an index 2, a seek 2 plus one per hundredfold of the tree's rows, an entry of an index that
  does not cover the statement 2 plus a seek into the table plus 1; a pair put into or probed in a hash table 1. A
  hash table of r rows of width w (the needed columns' widths plus 1 each, 9 per key column and 32) makes the least
  power of two b of batches with r w <= b times the query memory, and costs 2 r w (b - 1)/(b 4096) for its files
  plus b - 1 more runs of every loop before it. Every number is computed with `+ - * /` alone (11.9).
- **Access paths.** For each table: one `seek_eq` when `=` gives every primary key column; a **prefix** of the
  primary key or of an index fixed by `=`, then perhaps a **range** on its next column (`<`, `<=`, `>`, `>=`, each
  side at most once), as `seek_ge` and a test of each key; a scan of the whole table. A `float` column never starts
  or extends a prefix. The cheapest wins; on a tie, the order just given, the primary key before indexes, covering
  indexes before others, then by name.
- **Join order and methods.** A plan adds one table at a time (left-deep). Each table after the first joins by a
  **nested loop** (its access path runs once per row of the tables before it; when the path reads their columns,
  an **index nested loop**) or by a **hash join** on the conditions `a = b` that tie it to the tables before, both
  sides of one type, not `float`: its rows, found by its cheapest path and filtered by its own conditions, are put
  into a hash table before any loop runs, under the key of their side of those conditions, and each row of the
  tables before probes it with the other side's key. A NULL key is neither put nor probed. Only tables that a
  condition ties to those already joined are candidates for the next step, unless none is (a cross product). Up to
  10 tables, every left-deep order is weighed by dynamic programming over the sets of tables, keeping the cheapest
  plan of each set (Selinger et al., 1979); beyond that, a greedy search adds the cheapest next table. A method
  switched off with `set_join_methods` costs 10^10 more, so it is chosen only when nothing else can be.
- **The program.** Hash tables are built first, each by its own loop; then one loop per step, nested in order;
  each condition is tested in the first step whose tables it reads; the body of 13.4.2 (sorters for `GROUP BY` and
  `ORDER BY`, aggregates, `LIMIT`) is unchanged. After the loops, a `next_batch` per hash table, innermost first,
  jumps back to the start of the loops for its next batch. The program's name is `select.` and the tables' names
  joined by `.`.
- **`EXPLAIN QUERY PLAN statement`** returns the plan, one line per step, numbered by step: the table, its access
  path, its tests, the estimated rows after the step and the cumulative cost (`2 hash join posts AS p on p.author =
  f.dst (est 25 rows, cost 4049)`), and a line for each sorter or aggregate. **`EXPLAIN ANALYZE statement`** runs
  the statement and adds to each line the rows the step actually produced (`actual 40 rows`), counted at the
  instruction where a row of the step passes its tests, then a line with the rows, instructions, page fetches and
  pairs hashed of the run. `EXPLAIN ANALYZE` of a statement that writes writes. `EXPLAIN ANALYZE t`, where no
  statement follows `ANALYZE`, is the plain `EXPLAIN` (13.4.2) of `ANALYZE t`.

13.4.4 **SQL, chapter 16: documents.**

- **The type.** `json` is a column and value type (2.1.8); `jsonb` is another name for it. A string literal where
  json is expected is read as JSON text when the statement compiles (22P02 at the literal), and so is `JSON
  'text'` (or `jsonb 'text'`); `CAST(e AS json)` of a text value reads it at run time (11.6). A json value prints as
  its text (3.3); platodb assembly writes it `json'{"a": 1}'` (7.1). Operators and functions other than those below,
  `=`, `<>`, `IS [NOT] DISTINCT FROM` and `IS [NOT] NULL` do not take json (42883, `operator does not exist: json +
  int`). `CREATE COLLECTION name` makes a collection (5.5).
- **The query functions.** `JSON_VALUE(doc, 'path' [RETURNING type] [behavior ON EMPTY] [behavior ON ERROR])`,
  `JSON_QUERY(doc, 'path' [RETURNING json | text] [wrapper] [behavior ON EMPTY] [behavior ON ERROR])` and
  `JSON_EXISTS(doc, 'path' [behavior ON ERROR])`. `doc` is a json expression, or text, which is read as JSON (42804,
  `JSON_VALUE needs a json document, not int`); the path is a string literal (0A000 for anything else; `PASSING` is
  0A000), parsed when the statement compiles (11.11). JSON_VALUE returns the path's one scalar item as its
  `RETURNING` type (text by default; not json or bytes, 42804), converted as `json_scalar` does (8.2.12); JSON_QUERY
  returns the one item, or with a wrapper (`WITH [UNCONDITIONAL] [ARRAY] WRAPPER`, `WITH CONDITIONAL [ARRAY]
  WRAPPER`, `WITHOUT [ARRAY] WRAPPER`, the default) the items in an array, the conditional wrapper only when there
  is more than one; JSON_EXISTS returns whether the path selects any item. **ON EMPTY** applies when the path
  selects no item, wrapper or not: `NULL` (the default) or `DEFAULT expr` for JSON_VALUE and JSON_QUERY, `EMPTY
  [ARRAY]` or `EMPTY OBJECT` for JSON_QUERY; `ERROR ON EMPTY` is 0A000 (a strict path makes a missing member an
  error instead). **ON ERROR** applies to the errors of 8.2.12 and 11.11: `NULL` (the default), `ERROR` (the error is
  raised), `DEFAULT expr`, `EMPTY [ARRAY]`, `EMPTY OBJECT` for JSON_QUERY, and `FALSE` (the default), `TRUE`,
  `UNKNOWN`, `ERROR` for JSON_EXISTS. A behavior a function does not have is 42601 (`invalid DEFAULT 1 ON ERROR
  behavior for JSON_EXISTS`). A NULL document gives NULL. A result column is named `json_value`, `json_query` or
  `json_exists`. Each call compiles to `json_path` on an item cursor of its own, then `json_one` and `json_scalar`
  (JSON_VALUE), `json_one` or `first` and `json_wrap` (JSON_QUERY), or `first` (JSON_EXISTS), each error label at the
  ON ERROR code, or on the next instruction for `ERROR ON ERROR`. `[conf: sql/json.sql]`
- **JSON_TABLE.** In `FROM`, `JSON_TABLE(doc, 'path' COLUMNS (column, ...)) [[AS] alias]`, where a column is `name
  FOR ORDINALITY` (the item's position from 1, an int), `name type [PATH 'path']` (JSON_VALUE of the item, or
  JSON_QUERY for type json; the path is `$."name"` without PATH) or `name bool EXISTS [PATH 'path']`, is a table with
  one row per item the path selects from the document; NULL ON EMPTY and NULL ON ERROR (FALSE for EXISTS) for each
  column. `doc` may read the columns of tables before it in `FROM` (a lateral join, as in PostgreSQL), not its own
  or later ones (0A000). It is joined innermost: the planner plans the stored tables (13.4.3), and each JSON_TABLE
  is a loop over an item cursor inside their loops, in `FROM` order; a condition on its columns is tested in its
  loop. `EXPLAIN QUERY PLAN` gives it a line `2 nested loop, items of '$.links[*]' in p.doc: JSON_TABLE jt`. NESTED
  PATH, PASSING, `AS path_name`, the table's ON ERROR and EXISTS columns of a type other than bool are 0A000.
  `[conf: sql/json.sql]`
- **Path indexes.** `CREATE INDEX` takes a JSON_VALUE of a json column as a term (5.5); anything else that is not a
  column is 0A000 (`platodb indexes columns, and paths with JSON_VALUE`), and so is a JSON_VALUE with another
  behavior than NULL or on something other than a column (`a path index is JSON_VALUE(column, 'path' [RETURNING
  type]) in platodb`). Each term becomes a **virtual column** of the table, numbered after its stored columns:
  wherever a statement has `JSON_VALUE` of that column with the same canonical path (11.11), the same `RETURNING`
  type and the default behaviors, the binder puts the virtual column in its place, so the planner's access paths
  (13.4.3) seek the index by it, and an index whose columns cover the statement's needs is read without the table.
  A virtual column a plan does not read from an index is computed from the document. `INSERT`, `UPDATE` and
  `DELETE` compute each path index's term with the same instructions to write and delete its entries.
- **Statistics.** `ANALYZE` (13.4.3) also keeps statistics for each virtual column, under the column name
  `JSON_VALUE(doc, '$.city')` (the term's text as the index definition has it), and the planner's estimates use
  them. A json column's statistics keep its counts but no common values and no histogram.
- **Counts.** A run's `Stats` include the items `json_path` selected (11.10); `platodb sql` and `EXPLAIN ANALYZE`
  print them (`100000 items from paths`).

13.4.5 **SQL, chapter 17: property graphs and GRAPH_TABLE.**

- **DDL.** `CREATE PROPERTY GRAPH name VERTEX TABLES (t [KEY (c)], ...) EDGE TABLES (e [KEY (c, ...)] SOURCE KEY (c)
  REFERENCES t [(k)] DESTINATION KEY (c) REFERENCES t [(k)], ...)` makes a graph (5.6), and `CREATE GRAPH name EDGE e
  FROM t TO t, ...` is the short form: each vertex table once, in order of mention, and each edge's source and
  destination the first two columns of its table's primary key (0A000 if it has one). Checks: every table exists
  (42P01); a vertex table's key is its primary key, one column (0A000); an edge table's `KEY` is its primary key
  (0A000); a `REFERENCES` names a vertex table of the graph (42704) by its key (0A000); a source or destination is
  one column (0A000) that exists (42703) and has the type of the vertex key (42804); a table is a vertex table, or
  an edge table, once (42712). It is a host operation (13.3), like `CREATE INDEX`: one transaction writes the row
  of `platodb_graph` and the indexes 5.6 calls for. `EXPLAIN CREATE PROPERTY GRAPH` prints what it would do. `DROP
  PROPERTY GRAPH name` (or `DROP GRAPH name`) removes it (42P01 if there is none, 42809 for a name that is not a
  graph). `SELECT * FROM g` of a graph is 42809.
- **GRAPH_TABLE.** In `FROM`, `GRAPH_TABLE (g MATCH pattern [WHERE e] COLUMNS (e [AS name], ...)) [[AS] alias]` is a
  table with one row per match. A pattern is one path: `(v)`, then any number of edges each followed by a vertex.
  A vertex is `( [var] [IS label] [WHERE e] )`; an edge `-[ [var] [IS label] [WHERE e] ]->` (source on the left),
  `<-[ ... ]-` (source on the right), or `->`, `<-` with nothing between, each optionally followed by a quantifier
  `{n}`, `{n,m}` or `{,m}` (n defaults to 0). A label is a table of the graph (42704 if it is not); an element
  without one takes it from the edges beside it, or the graph's one table of its kind (0A000 if it has several). A
  vertex label that disagrees with its edges is 0A000. A variable names an element; the same variable on two
  vertices is the same vertex (a cycle), and on an edge and another element 42712. WHERE inside an element and
  after the pattern may read any element's columns as `var.column`, constants and parameters; COLUMNS likewise. The
  output columns are named as items are (13.4.1), duplicates 42701. Refused with 0A000: a quantifier with no upper
  bound (`*`, `+`, `{n,}`), a variable or WHERE on a quantified edge, an edge of either direction (`-[ ]-`), more
  than one path pattern, a parenthesized path, WHERE in an element with no variable, more than one GRAPH_TABLE in
  a query or one with a JSON_TABLE; a lower bound above the upper is 42601.
- **Matches.** A match binds each vertex to a vertex and each edge to an edge, so that every edge goes from the
  vertex on its source side to the one on its destination side and every WHERE is true; a quantified edge
  `{n,m}` matches every **walk** of n to m edges of its table in its direction (vertices and edges may repeat,
  SQL/PGQ's default `WALK`), the walk of 0 edges matching one vertex twice. Each match is a row, so the rows of a
  pattern are those of the join it stands for: `(a)-[e IS follows]->(b)` the rows of `users a, follows e, users b
  WHERE e.src = a.id AND e.dst = b.id`, under the promise of 5.6.
- **The program.** The walk starts at the end of the pattern the planner (13.4.3) finds cheaper, with the
  conditions on that vertex alone as its access and tests, and goes along the pattern to the other end; on a tie,
  at the left. Each edge is a loop: `expand` (9.3) of the walk's last vertex into a sorter of its own, on the
  adjacency keyspace of the direction the walk takes it (5.6), then the neighbor's key from part 1 of each pair; the
  edge's columns, when read, from the pair or, through an index, by `seek_eq` on the table. The next vertex's row is
  read by `seek_eq` only when its columns other than the key are read; an edge whose neighbor is NULL (a
  destination column outside the key) leads nowhere. A quantified edge `{n,m}` is m nested loops, one sorter each,
  that put the key of each walk's end at depth n to m into one more sorter, then a loop over that sorter: the rest
  of the pattern and the query are written once, whatever m is. Every condition is tested at the first step that
  knows its columns. (Chapter 17.) The GRAPH_TABLE's loops go inside the stored tables' loops (as JSON_TABLE's,
  13.4.4), and the query's conditions on its columns are tested in the innermost. (Chapter 18.) The planner places
  them (13.4.6). `EXPLAIN QUERY PLAN` gives the walk a line per
  step: `1 graph social: seek users AS a by its key (a.id = 4242)`, `2 expand a -[e IS follows]-> b by follows's
  key, then seek users AS b by its key`, `2 walk a -[follows]->{1,3} b by follows's key`, `2 expand c <-[follows]- f
  by index follows_dst`.
- **Counts.** `platodb sql` and `EXPLAIN ANALYZE` print the edges `expand` copied (`126 edges expanded`, 11.10).
  `[conf: sql/graph.sql]`

13.4.6 **SQL, chapter 18: walks in the planner.**

- **A walk is a relation.** A GRAPH_TABLE is one relation of the join (13.4.3), with the tables of `FROM`. Its
  columns are its COLUMNS; its **ends** are the output columns that are the key column of its first vertex or of
  its last vertex. A condition of the query's WHERE on its columns alone or with other relations' columns is a
  conjunct of the join like any other.
- **Its estimate.** From the statistics (13.4.3): an edge's **degree** is its table's rows over its source vertex
  table's rows (destination's, walking backwards); a hop costs one seek of the edge table, or its index, plus
  degree rows; a quantified edge `{n,m}` sums its levels' walks. A walk **from one start vertex** gives the product
  of its hops' degrees (`per_start`) at the sum of its hops' costs; on its own, the walk starts at the end chapter
  17 chooses, with that vertex's access and tests, and gives (start vertices) x `per_start` rows.
- **Access paths.** A walk has two: **driven**, when a conjunct `end = e` (either side) has an `e` that reads only
  relations before it, which seeks the end's vertex by its key (cost: one seek of the vertex table plus the walk
  from one start), walking from that end, backwards when it is the last vertex; and **on its own** (cost: its own
  start plus its walks). The planner's dynamic programming (13.4.3) chooses among them and the tables' paths as it
  does among tables: a driven walk is a nested loop; no hash table is built from a walk. A driven walk's seek is
  its first step; the walk's other steps, and the conditions on its vertices and edges, are as 13.4.5 has them.
- **Plan lines.** The walk's lines (13.4.5) take its place in the plan, numbered in order, the first with the
  join's prefix: `2 nested loop, graph social: seek users AS a by its key (a.id = me.id)`, then `3 expand a
  -[follows]-> f by follows's key`; `nested loop, each time graph social: ...` for a walk run on its own inside
  another loop. `[conf: sql/crossmodel.sql]` `[conf: platodb/tests/crossmodel.rs]`

13.4.7 **Linking: several requests, one program** (chapter 18). `link(name, parts)` (`platodb_vm::link`) makes one
program of the programs of several requests, which runs them in order in one transaction:

- Its first instruction is `begin write` if any part has a `begin write` or a cursor of mode write, else `begin
  read`. Each part's `begin` is dropped, and each part's last instruction, `halt`, is dropped too when another part
  follows it (the next part's first instruction comes next); any other `halt` of a part that is not the last becomes
  `jump` to the next part's first instruction. The last part's `halt` commits.
- Each part's registers, cursors and constants follow the parts before it: its operands of those kinds are offset by
  the counts before it, and its labels move with its instructions. Parameters keep their order, so the linked
  program's parameters are the first part's, then the second's, and so on.
- Results: the parts that `emit` must declare the same results (6.6), which the linked program declares;
  otherwise 0A000 (`request N returns other columns than the requests before it`). A part with `commit` or
  `rollback` is 0A000 (`request N ends its own transaction`).
- The linked program is verified (10) like any other. A run that fails anywhere rolls back every part's writes: the
  transaction is the program's (12.6). `explain` prints it. `platodb txn FILE [explain]` reads one request a line,
  `sql STATEMENT` or a key-value request (13.4, chapter 12's text form), and the conformance scripts have `txn REQUEST
  ; REQUEST ...` and `explain txn ...`. DDL, and other host operations, are not programs and are not linked
  (0A000). `[conf: kv/txn.kv]`

13.4.8 **SQL, chapter 19: layouts and column scans.**

- `CREATE TABLE ... WITH (layout = auto | rows | columnar)` and `ALTER TABLE t SET (layout = ...)`, 5.7; `EXPLAIN
  ALTER TABLE` prints the host operation. The writing statements (`INSERT`, `INSERT ... SELECT`, `UPDATE`,
  `DELETE`) of a table with a copy open a `write` column cursor on it and, after each row put or deleted in the
  table, `col_put` or `col_delete` the same key: an update that moves a key deletes the old one.
- **Access path.** For a query of one table that has a copy, the planner prices a **column scan** beside the row
  plans of 13.4.3: groups x (2 + columns read x 2), with groups = estimated rows / 1,024 rounded up, against a
  scan's 3 per row. It takes the column scan when it is cheaper, which for a scan of the whole table is nearly
  always, and for a key seek or a narrow index range never. Joins, walks and documents read rows. The program is a
  group loop (`first`, `next`) over a column cursor. Conditions `column op value`, op one of `=`, `<`, `<=`, `>`,
  `>=`, the value a constant or parameter of the column's type, become **batch filters** (`sel_*`); the others are
  tested row by row. When the query is an aggregate without `GROUP BY`, every condition is a batch filter and every
  aggregate's argument a plain column (or `count(*)`), the aggregates are **folded per group** (`sel_count`,
  `col_*`; `avg` from a sum and a count); otherwise a row loop (`row_first`, `col`, `row_next`) inside the group
  loop feeds the rows to the code of 13.4.2. `EXPLAIN QUERY PLAN` prints `scan posts by its column copy
  posts_columns (author, at), batch filter at >= ..., aggregates folded per group`; `EXPLAIN ANALYZE` counts a folded
  scan's loop in groups.
- **Policy** (the `auto` layout), after a JIT's tiers (HotSpot compiles a method after enough calls and
  deoptimizes it when its assumptions break): the database counts, per table and per connection, the statements that
  scanned it whole and those that wrote it. Before a run, a scan that makes the count of scans at least 3, more than
  the writes, of a table with at least 2,048 rows (by `ANALYZE`, 13.4.3), builds its copy, and the run already reads
  it; a write that makes the writes at least 8 and more than 4 per scan drops it. Either resets the table's counts and
  adds one to the schema version (13.3). The policy changes plans and counts, never rows (9.4).

13.4.9 **SQL, chapter 22: what pgbench sends.** `pgbench -i -I dtGp` and its built-in TPC-B-like script need:

- `DROP TABLE|INDEX [IF EXISTS] name, ...`: with `IF EXISTS`, a name that does not exist gives the line `table "x"
  does not exist, skipping` (a server sends it as a NOTICE) instead of 42P01.
- Type names `char(n)`, `character(n)`, `bpchar`, `varchar(n)`, `character varying(n)`, all `text` (the length is
  read and not kept); `WITH (fillfactor = n, layout = ...)`, a list in which `fillfactor` is accepted and ignored.
- Tables without a primary key (5.2), and `ALTER TABLE t ADD PRIMARY KEY (c, ...)`: a host operation that copies
  every row into a new tree keyed by the columns, points the catalog entry at it, rebuilds a column copy if there is
  one and frees the old tree, in one transaction; a NULL in a key column is 23502 (`column "aid" of relation "t"
  contains null values`), a key twice is 23505 (`could not create unique index "t_pkey": key (2) is duplicated`),
  a table that has a key already 42P16, one with indexes 0A000.
- `TRUNCATE [TABLE] name, ...`: a host operation that gives each table, its indexes and its column copy a new empty
  tree and frees the old ones, in one transaction.
- `generate_series(a, b) [[AS] alias]` in `FROM`, with `a` and `b` integer constants (else 0A000): a relation of one
  `int` column named by the alias (`generate_series` without one) holding `a` to `b`, none if `b < a`. It compiles to
  a counted loop (8.2.1) whose count is loaded from the constant `b - a`, so the verifier bounds it (10.6). `EXPLAIN
  QUERY PLAN` prints `generate_series g: the integers 3 to 5`.
- `CURRENT_TIMESTAMP`, the same as `now()` (13.2).
- `BEGIN`, `COMMIT`, `ROLLBACK` and their other spellings (12.7).

`[conf: sql/pgbench.sql]` `[conf: sql/blocks.sql]`
TODO (a later update): WebAssembly component interface; inputs and outputs; the verifier as the trust boundary.

### 13.6 The JIT contract
(Chapter 23.) An implementation MAY compile a verified program to machine code and run that instead of
interpreting it. A compiled run MUST be observably equivalent to the interpreted run of the same program on the
same database and host: the same rows in the same order, with the same bits; the same changes; the same error
(SQLSTATE, message and instruction), at the same point of the run; the same instructions counted (`Stats.steps`)
and the same counts of every cursor, sorter, hash table and group table. Only the counts that say how the run was
executed MAY differ: the instructions compiled code ran (`Stats.compiled`), its entries (`Stats.entries`), and the
fuel checks (`Stats.checks`, `fuel_checks`: one a block instead of one an instruction, 11.10). An unverified
program (10.8) MUST NOT be compiled. A traced or profiled run is interpreted.

platodb's JIT (`platodb-jit`) writes a verified program as one WebAssembly module whose function `run(entry,
base)` runs from instruction `entry`, a block's first, and returns the index of the next instruction it hands
back. It compiles the instructions that need nothing but registers holding one machine word (`bool`, `int`,
`float`, `timestamp`): jumps and `loop`, `load` of such a constant, `move`, `and`, `or`, `not`, the comparisons
and `is_distinct` of two such registers of one type, `add`, `sub`, `mul`, `div` and `rem` of ints or floats,
`neg`, and `cast` between int and float. Every other instruction is **handed back**: the interpreter runs it,
then compiled code goes on. Compiled code never calls the store. An instruction that would raise an error is
handed back before it changes anything, and the interpreter raises the error. A block (a run of instructions
entered only at its first, ending at a jump, a jump target, or an instruction handed back) is charged in steps
and fuel when it is entered; a block cut short gives back what it did not run. The word registers live in the
module's memory at `base`: a 32-byte header (fuel, steps, blocks, 8 bytes each, little-endian) and 16 bytes a
register (a 4-byte flag, 0 for NULL, at +0, and the value's 8 bytes at +8). Natively the module runs in wasmtime
(Cranelift); in a browser (13.1) in the browser's own engine, the module importing platodb's memory.

When to compile: with the JIT on (`PLATODB_JIT`: `off`, `always`, `on`, or a number), a program is compiled once
its runs together have executed that many instructions (60,000 for `on`); a run that reaches the count switches at
its next block, and later runs of the same prepared program start compiled. `PLATODB_TRACE=jit` prints a line per
compiled program. The build without the cargo feature `jit` never compiles. `[conf:
platodb-jit/tests/suite.rs]` (every `vm/` program both ways) `[conf: platodb-jit/tests/diff.rs]` (random programs
both ways) `[conf: code/ch23-jit/test/suite.mjs]` (the suite compiled in browsers)

### 13.7 The PostgreSQL wire protocol
(Chapter 22.) `platodb serve FILE` (crate `platodb-server`) serves one database file to clients of PostgreSQL's
frontend/backend protocol, version 3 (PostgreSQL 19's documentation, chapter "Frontend/Backend Protocol"). It
listens on 127.0.0.1:5433 unless `--listen` names another address. Each connection gets a thread and a database
object of its own (13.3), opened with the CLI's options, a busy timeout of 10 seconds (`--busy-timeout`) and group
commit (12.4); at most 100 connections at once (`--max-connections`; one more is refused with 53300).

- **Startup.** An SSLRequest or GSSENCRequest is answered `N` (no encryption). The startup message must ask for
  protocol 3.0 to 3.2; a newer minor version or `_pq_.` options get NegotiateProtocolVersion. Authentication is
  **trust**: AuthenticationOk, with no password asked, whatever the user name. The database name is ignored: the
  server has one file. Then ParameterStatus for `server_version` (`19.0 (platodb 0.1.0)`: clients pick their catalog
  queries by it), `server_encoding` and `client_encoding` (`UTF8`), `DateStyle` (`ISO, MDY`), `IntervalStyle`,
  `TimeZone` (`UTC`), `integer_datetimes` and `standard_conforming_strings` (`on`), `is_superuser`,
  `session_authorization`, `default_transaction_read_only`, `in_hot_standby`, `application_name`; BackendKeyData
  (the session's number and a random key of 4 bytes, 32 under 3.2); ReadyForQuery. A CancelRequest is read and its
  connection closed: cancelling is not implemented.
- **Types.** `bool` 16, `int` as `int8` 20, `float` as `float8` 701, `text` 25, `bytes` as `bytea` 17, `timestamp`
  1114, `json` as `jsonb` 3802. Text form: PostgreSQL's output (`t`/`f`; float8out's shortest form, with an exponent
  below 1e-4 and from 1e15; `\x` and hex; `YYYY-MM-DD HH:MM:SS[.ffffff]` without trailing zeros). Binary form:
  big-endian integers and IEEE bits, microseconds since 2000-01-01, jsonb's version byte 1 and the text.
- **Simple query.** A Query's text is split into statements (13.4.1); each gets RowDescription (if it has results),
  DataRows, and CommandComplete (`SELECT n`, `INSERT 0 n`, `UPDATE n`, `DELETE n` from `written`, 13.3; `CREATE
  TABLE`, `BEGIN` and so on); an error ends the rest. Several statements with no `BEGIN`, `COMMIT` or `ROLLBACK` among
  them run as one transaction block. An empty query gets EmptyQueryResponse. Then ReadyForQuery with the status `I`
  (no block), `T` (a block) or `E` (a failed block).
- **Extended query.** Parse prepares (and verifies) the statement; an unnamed one replaces the last. Its parameter
  types are its program's parameter registers' (**OID-0 inference**: the compiler typed each `$n` by where it
  stands, 13.4.1), unless the client declared one. Bind gives a portal the arguments, text or binary per the format
  codes, read as each parameter's type (22P02 for a text that is not one), and the result formats. Describe
  answers ParameterDescription and RowDescription (or NoData). Execute runs the portal to its end, or to its row
  limit with PortalSuspended. Close drops a statement or a portal; Sync ends the exchange (outside a block, a run
  left in the middle ends there) and sends ReadyForQuery; Flush sends what is buffered. After an error, messages are
  read and dropped until Sync. `DEALLOCATE [PREPARE] name | ALL` drops the session's prepared statements.
- **Errors and notices.** ErrorResponse carries `S`, `V` (`ERROR`), `C` (the SQLSTATE; XX000 for an error without
  one), `M` and, for a SQL error, `P` (the character position). The notices of `take_notices()` and the `skipping`
  lines of `DROP ... IF EXISTS` go out as NoticeResponse.
- **psql's catalog queries.** platodb has no `pg_catalog`. The queries psql 19 sends for `\dt`, `\di` and `\d
  TABLE`, known by their leading comment (`/* Get matching relations */` and the others), are answered from the
  catalog: tables and indexes with OIDs from 16384, columns with PostgreSQL's type names (`bigint`, `double
  precision`, ...), the primary key shown as the index `t_pkey`. psql's other queries of `\d` get no rows. Any other
  query naming `pg_catalog.` or `information_schema.` is 0A000.
- **Not implemented:** passwords (SCRAM-SHA-256), TLS, cancel requests, COPY, function calls (0A000), LISTEN and
  NOTIFY, replication, `\d+`. `[conf: platodb-server/tests/wire.rs]` `[conf: code/ch22-server/run.sh]`

### 13.8 Plugins
(Chapter 25.) A **plugin** is a front end (13.4) that platodb loads at run time: a WebAssembly module (core
WebAssembly 2.0, as wasmtime 51 accepts it), crate `platodb-plugin`. The host runs it on a request in the plugin's
own language and gets back a program in platodb assembly (7), which is then treated like a program from anyone
else: assembled (6.7), verified (10), admitted (13.8.3) and run. The plugin never runs inside a transaction and never
sees a row. The command line runs one with `platodb plugin [explain] FILE PLUGIN.wasm REQUEST` (cargo feature
`plugin`); `explain` prints the program instead of running it, and `PLATODB_TRACE=plugin` prints the catalog the
plugin was shown and what the request cost it.

13.8.1 **The ABI.** The module MUST import nothing and MUST export a memory `memory` and three functions:
`plugin_abi() -> i32`, which returns the ABI's version, 1; `plugin_alloc(len: i32) -> i32`, which returns the
address of `len` bytes the host may write; and `plugin_compile(cp, cl, rp, rl: i32) -> i64`. For each request the
host makes a new instance, calls `plugin_abi` (39000 for another version), writes the catalog (13.8.3) and then the
request, each as UTF-8 in room from `plugin_alloc`, and calls `plugin_compile` with their addresses and lengths. The
result holds the answer's address in its high 32 bits and its length in its low 32. The answer is UTF-8 text:
`ok`, a newline and the program, or `error`, a newline and a message about the request, which the host reports
as 42601. The host checks every address and length it is given against the instance's memory; an answer outside
it, longer than 1 MiB, not UTF-8, or starting with neither word is 39000. The instance is dropped after the call:
nothing a plugin computes survives from one request to the next. A module with any import, without one of the
exports, or with an export of another type is refused when it is loaded (39000).

13.8.2 **Limits.** A request runs with 10,000,000 units of wasmtime's fuel (most instructions cost one unit; the
module's start-up, such as copying its data segments into memory, counts too), a memory that may grow to 16 MiB,
and a WebAssembly stack of 512 KiB. NaNs are canonicalized, so a plugin's answer does not depend on the CPU. The run
stops at once with 54000 (`plugin pipeline.wasm used up its fuel of 10000000`) when the fuel is spent; with 53200
(`plugin hog.wasm asked for 1074987008 bytes of memory; its limit is 16777216`) at the `memory.grow` that would pass
the limit; and with 38000 (`plugin snoop.wasm stopped: wasm trap: out of bounds memory access, after 18122 fuel`) on
any other trap: an access outside its memory, `unreachable` (a Rust panic), an exhausted stack, an integer divided
by zero. None of these can touch the database: the plugin has run before any transaction begins.

13.8.3 **What a plugin sees and may touch.** The host shows a plugin the file's SQL tables, except platodb's own
(`platodb_stat`, `platodb_graph`), one line each: `table NAME` and, for each stored column in table order,
`COLUMN:TYPE:k`n or `:v`n (key part n, value column n). Key-value keyspaces (5.4) and the catalog are not shown.
For each edge table of a property graph (5.6) whose key is (source column, destination column), it adds `edge
TABLE FROM TO`. The program a plugin returns MUST declare cursors on shown tables only, each in mode `read`, besides
any scratch cursors (sorters, hash tables, item cursors, group tables); otherwise it is refused with 42501 before
it runs. The verifier has already proved that a program writes through write cursors only (10.4, 10.5), so a program
admitted this way reads only what the plugin was shown, and writes nothing. `[conf:
platodb-plugin/tests/sandbox.rs]` `[conf: code/ch25-plugins/run.sh]`

13.8.4 **Not in this edition.** Plugins that write; plugins in the browser build; user-defined functions called
from SQL; a component-model (WIT) interface; plugins stored in the database file.

---

## 14. Conformance

### 14.1 What conformance means
(Chapter 10.) An implementation conforms when every case of the suite produces exactly the expected bytes: for a
vector, its encoding; for a program, every row it emits, its counts, and its error with code, message and
instruction. Two conforming implementations therefore print the same transcript (14.6) of the cases' output.
Instruction counts and the bytes of the files a case leaves are not expected outputs, since a writer chooses how
to split pages (4.4.5); builds of one implementation compare them too (11.9).

### 14.2 Case format
(Chapter 10.) The suite is the folder `conformance/`, with LF line endings in every file.

- **Vectors**, `format/keys.txt` (3.2) and `format/rows.txt` (3.1): one case per line, values as platodb literals
  (7.1), then `=>`, then the bytes in hex. A row's values are written in parentheses: `(-2, 'Ada', NULL)`. Lines
  starting with `#` are comments.
- **Programs**, `vm/NAME.pasm` with `vm/NAME.expected`: programs in platodb assembly, each starting at its
  `.program` line, run in order on one new, empty database, each run with no arguments and the suite's host
  (13.2.3). For each program the expected output holds `== NAME`, each emitted row as `(v, v, ...)` in the literal
  syntax, and then either `N rows, M changes` or the error as 2.8 prints it. (Chapter 11.) Each program is verified
  first; a rejected one prints only its rejection as 10.7 prints it, and does not run.
- **Scripts**, `kv/NAME.kv` with `kv/NAME.expected` (chapter 12): commands of the text form of 13.3 and 13.4, one
  per line (`#` lines are comments), run in order on one new, empty database: `create NAME key=T,... [value=T,...]`,
  `drop NAME`, `keyspaces`, the requests of 5.4, `explain REQUEST`, `run NAME [ARGS]` and `store NAME` for the
  program of that name in `kv/NAME.pasm`, and `call NAME [ARGS]` for a stored one. For each command the expected
  output holds `> ` and the command, then what it prints (rows as for programs; a keyspace as
  `sessions (text) -> (int, timestamp)`), then, for a run, `N rows, M changes`, or its error or rejection.
- **SQL**, `sql/NAME.sql` with `sql/NAME.expected` (chapter 13): SQL statements, one per line, with or without a
  final `;` (`--` lines are comments), run in order on one new, empty database. For each the expected output holds
  `> ` and the statement, then what it prints: `created table users (int) -> (text, text, timestamp)`; for a query
  `columns: name text, ...`, its rows, and `N rows, M changes`; for `EXPLAIN` the program's lines; or the error as
  2.8 prints it and, for an error with a position, psql's two lines (`LINE 1: ...` and the caret). (Chapter 14.)
  For `CREATE INDEX`, `created index users_city on users, 5 entries`; for `DROP`, `dropped table posts`.
- (Chapter 14.) The suite's host gives a sort memory of 4,096 bytes (13.2.4). A program whose sorters spilled adds
  `, N pairs sorted in M runs` to its counts line.

### 14.3 Required platforms
(Chapter 10; chapter 20 adds the browsers.) Native builds for Linux (x86-64, arm64), macOS (arm64, x86-64) and
Windows (x86-64), and `wasm32-wasip2` under wasmtime, each pass every case and print the same transcript.
(Chapter 20.) So does `wasm32-unknown-unknown` in a dedicated worker of Chromium, Firefox and WebKit, run by
`code/ch20-browser/web/suite.html` on the suite's files fetched over HTTP; the first line of its summary names the
build `wasm32-none`.

### 14.4 File interchange cases
(Chapter 21.) A database file written by any build MUST open, pass `platodb check` and give the same answers on
every other, with no conversion. `code/ch21-cli/run.sh` checks one direction of each: the native social example's
file is read by the shell, by C through the C ABI and by Python through the binding, which print the same bytes for
the same questions; it is exported (4.12), imported into each browser's OPFS (13.1.4), changed there, exported
again, and the CLI, C and Python read the browser's file with the same answers, while a native connection that makes
the same change leaves the same bytes. Chapter 21 also opens a file written on macOS on Linux and the reverse.
Chapter 20's round trip (4.12) is the other direction.

### 14.5 Intrinsic equivalence cases
(Chapter 14.) Every `sql/*.sql` case is run twice, with intrinsics and with each intrinsic run as its reference
program (9.1); the output, apart from the programs `EXPLAIN` prints and the instruction an error names, and the
files the case leaves MUST be the same (`platodb-conformance/tests/suite.rs`). `vm/sorter.pasm` runs `index_seek`
on an entry whose row exists and on one whose row does not. (Chapter 17.) Every `vm/*.pasm` program is run expanded
too, and MUST emit the same rows and changes, or fail with the same error, or be rejected both ways; only the edges
`expand` counts may differ. `vm/graph.pasm` runs `expand` on a vertex with edges, with none, with NULL, on text keys
that share a byte prefix but not a key prefix, and for two hops on one cursor; `sql/graph.sql` runs both ways like
every SQL case, and `platodb/tests/graphs.rs` compares ten patterns with the joins they stand for, both ways, on
three random graphs. (Chapter 19.) Every `sql/*.sql` case is run once more with a copy on every table and no policy
(`set_default_columnar`), and each statement's output, its lines sorted, MUST be the same as on the rows; `sql/columns.sql`
fixes the column plans and programs, `vm/columns.pasm` the verifier's rules, and `platodb/tests/columns.rs` runs
random writes and queries on a table both ways.

### 14.6 Running the suite
(Chapter 10.) `platodb-conformance [DIR] [--transcript FILE]` runs every case in DIR (default `conformance`), the
vectors first, then the programs by file name, then (chapter 12) the scripts and (chapter 13) the SQL files by file
name; prints one line per file
(`vm/floats.pasm  10 programs  pass`, or `FAIL:` and the first line that differs), a total, and the number of lines
and the CRC32C of the transcript; and exits with status 1 if any case fails. The transcript is every case's actual
output, file by file, followed for each program file by the length and CRC32C of the database file and WAL it left.
The same binary built for `wasm32-wasip2` runs under `wasmtime run --dir conformance::conformance`. `--about` prints
what may differ below the spec: the target, the bits of `inf - inf` as the CPU makes them, and checksums of the
platform's maths library (11.5.3). (Chapter 11.) `--verdicts OUT FILE.pasm...` gives the verifier 10,000 damaged
copies of the programs in the files and 10,000 random programs, runs each one that loads, and writes every verdict
and run to OUT; two builds MUST write the same OUT (10.1). (Chapter 13.) `--sql FILE` prints what the statements
of one SQL file print, the text of its `.expected` file once checked. (Chapter 14.) `--vm FILE` does the same for
a `vm/*.pasm` file. `--slt FILE...` runs sqllogictest files (SQLite's format of records `statement ok|error` and
`query TYPES SORT`, answers as values one a line or `N values hashing to MD5`) and prints, for each file, how many
statements and queries gave the file's answer, and the SQLSTATEs of the others (since chapter 24 with the message,
numbers as `N`, and `halt` known); it is a measure, not part of conformance.

### 14.7 Testing beyond the suite
(Chapter 24.) The suite says what the right answers are for cases someone wrote. These checks make their own cases
and need no expected output; they are measures of an implementation, not part of conformance, and each prints its
counts and any failure with the seed or input that replays it.

- **Random SQL with oracles.** `platodb-conformance --random-sql N SEED [OUT]` makes random databases (one to three
  tables, every column type, composite and rowid keys, indexes, column copies, `ANALYZE`) and N random queries on
  them (joins, aggregates, `GROUP BY`, `LIMIT`), 50 a database, and checks each three ways: **TLP** (the rows of
  `WHERE p`, `WHERE NOT p` and `WHERE p IS NULL` together are the rows without the condition; for an aggregate, the
  three combined), **NoREC** (`count(*)` with `WHERE p` equals the number of rows for which `p`, computed in the
  select list, is true) and **LIMIT** (the first n rows of an ordered query are the first n of the same query
  without `LIMIT`). A disagreement is reduced (statements dropped, the condition shrunk) and printed as a script.
  OUT gets one line per check; two builds MUST write the same bytes, as for `--verdicts`.
- **Differential.** `examples/versus.rs` runs random databases and queries statement by statement on platodb and
  SQLite 3.54.1 (`rusqlite`, built in) and, given `pg=CONNINFO`, PostgreSQL through `psql`, and compares every
  table and every answer (values made comparable: booleans as 1 and 0, numbers to 10 significant digits). In this
  mode the generator keeps to SQL the three accept the same way (no `-0.0`, NaN, column copies or `ANALYZE`).
- **Deterministic simulation.** `--sim N SEED [FIRST]` runs SQL transactions (transfers, inserts with overflow
  pages, index updates, deletes) on `FaultVfs` in memory (13.1): a read that fails, a read that returns wrong bytes,
  a write that fails, a sync that fails, each at an operation the seed picks, in recovery too, then a power cut
  that keeps, loses or tears each write no sync made durable. After each cut, `platodb check` MUST pass and the
  table MUST hold exactly the transactions whose commit returned, plus perhaps the one whose commit returned an
  error. Nothing reads the clock or uses threads, so a seed replays a round exactly.
- **Isolation model.** `--txn-model N SEED DIR` interleaves three connections on one file in DIR (the platform's
  locks) and predicts every statement's rows or SQLSTATE from 12.2, 12.3, 12.5 and 12.7: one snapshot a
  transaction, taken by its first statement; 55P03 for a write while another connection writes; 40001 for a write
  whose snapshot is not the newest commit; 25P02 in a failed block. Any difference is a failure.
- **Fuzzing.** Five targets (`fuzz/`, cargo-fuzz with libFuzzer) call the checks of `platodb-conformance/src/fuzz.rs`
  with bytes the fuzzer makes: `format` (every decoder of chapter 3, 4 and 8 on the bytes; a key, row or document
  that decodes MUST encode to the same bytes), `program` (a program file loaded, run unverified and, if it
  verifies, verified, as `--verdicts` does, and its disassembly MUST assemble to the same bytes), `asm` (assembly
  text, the same), `file` (a database file and WAL with correct checksums put on every page and frame, then
  `platodb check`) and `sql` (statements on three small tables; afterwards every index MUST match its table). No
  input may make a panic. An input that found a bug is kept in `fuzz/regress/TARGET/` and replayed by `cargo test`.
- **Properties.** `tests/props.rs` (proptest): the same query before and after `CREATE INDEX` gives the same rows bit
  for bit; `ORDER BY` and `GROUP BY` give the same rows with 4,096 bytes of sort memory and with the default.
- **sqllogictest at scale.** `code/ch24-testing/slt.sh` runs `--slt` on the 622 files of SQLite's sqllogictest
  (the mirror at commit c93ac41) and sums the counts of failing records by SQLSTATE and message, numbers written
  `N` (`0A000 subqueries`, `42601 syntax error at or near "DISTINCT"`). A `halt` record stops the file unless a
  `skipif` or `onlyif` before it says otherwise.
- **`ALL`.** Since chapter 24 `all` is a reserved word: `SELECT ALL items ...` is `SELECT items ...`, and
  `f(ALL args)` is `f(args)`, as in SQL. `DISTINCT` in either place is still 42601.

---

## Appendix A.1 Error codes
(Chapter 10.) The codes a program can see, with PostgreSQL's condition names (`errcodes.txt` at REL_19_0). (Chapter
11.) The verifier rejects with the same codes (10.7); 24000, 25001, 25006, 25P01, 42804, 42846 and 42883 can no
longer be raised by a verified run except as 10.8 says.

| SQLSTATE | condition | message (examples) | raised by |
|---|---|---|---|
| 0A000 | feature_not_supported | subqueries are not supported in platodb; aggregates need a FROM clause in platodb; LEFT JOIN is not supported in platodb; JOIN ... USING is not supported in platodb; ERROR ON EMPTY is not supported in platodb (a strict path makes a missing member an error); platodb takes a JSON path as a string literal; NESTED PATH is not supported in platodb; request N ends its own transaction; request N returns other columns than the requests before it; request N is not a program (CREATE, DROP, ANALYZE, EXPLAIN): it cannot be part of a transaction in platodb | the SQL front end (13.4.2, 13.4.3, 13.4.4); linking (13.4.7) |
| 2203A | sql_json_member_not_found | JSON object does not contain key "city"; jsonpath member accessor can only be applied to an object | `json_path`, strict paths (11.11) |
| 2203C | sql_json_object_not_found | jsonpath wildcard member accessor can only be applied to an object | `json_path` (11.11) |
| 22033 | invalid_sql_json_subscript | jsonpath array subscript is out of bounds | `json_path` (11.11) |
| 22034 | more_than_one_sql_json_item | JSON path expression must return single item | `json_one` (8.2.12) |
| 22039 | sql_json_array_not_found | jsonpath array accessor can only be applied to an array | `json_path` (11.11) |
| 2203F | sql_json_scalar_required | JSON path expression in JSON_VALUE must return single scalar item | `json_scalar` (8.2.12) |
| 22P03 | invalid_binary_representation | invalid json encoding: bad json encoding: count larger than the value at offset 1 | `cast` from bytes to json (11.6) |
| 54001 | statement_too_complex | a JSON path has at most 32 steps; a JSON path nests at most 32 levels | the SQL front end, a loader (11.11, 3.5) |
| 21000 | cardinality_violation | (a `fail` of a front end) | `fail` (8.2.1) |
| 2201W | invalid_row_count_in_limit_clause | LIMIT must not be negative | `fail`, as SQL compiles LIMIT (13.4.2) |
| 2201X | invalid_row_count_in_result_offset_clause | OFFSET must not be negative | `fail`, as SQL compiles OFFSET (13.4.2) |
| 22003 | numeric_value_out_of_range | integer out of range; value out of range: overflow; value out of range: underflow | `add`, `sub`, `mul`, `div`, `neg`, `cast` (11.5, 11.6) |
| 22023 | invalid_parameter_value | invalid value for parameter "layout": "sideways" (auto, rows or columnar) | `CREATE TABLE ... WITH`, `ALTER TABLE ... SET` (5.7) |
| 22012 | division_by_zero | division by zero | `div`, `rem` (11.5) |
| 23502 | not_null_violation | null value in column "name" of relation "users" violates not-null constraint | `fail`, as SQL compiles NOT NULL (5.2) |
| 23505 | unique_violation | duplicate key value violates unique constraint "kv": key (1) already exists (the cursor's keyspace); could not create unique index "cities_name": key ('Pune') is duplicated | `insert` (8.2.8); `CREATE UNIQUE INDEX` (5.3) |
| 23514 | check_violation | (a `fail` of a front end) | `fail` (8.2.1) |
| 24000 | invalid_cursor_state | cursor c0 is not open; cursor c0 is not positioned on a key | cursor instructions (2.3) |
| 25001 | active_sql_transaction | there is already a transaction in progress; another statement is in the middle of its run: step it to its end or reset it | `begin` (12.1); the embedding API (13.3) |
| 25006 | read_only_sql_transaction | cannot open a write cursor in a read-only transaction; file is read-only for this platodb version | `open`, `put`, `insert`, `delete` (2.3); `begin write` on a file of a higher write version (4.13, chapter 21) |
| 25P01 | no_active_sql_transaction | there is no transaction in progress | `open`, `commit`, `rollback` (8.2.9) |
| 42501 | insufficient_privilege | permission denied: "catalog" is a system catalog (c0 is a write cursor); the plugin's program reads sessions, which the plugin was not shown; the plugin's program opens c0 on users to write; a plugin may only read | the verifier (10.4); `open` (2.3); admitting a plugin's program (13.8.3) |
| 42602 | invalid_name | invalid keyspace name "Sessions": a name is 1 to 64 of a-z, 0-9 and _, starting with a letter | making a keyspace (5.1) |
| 42939 | reserved_name | keyspace "kv" is built in | dropping a keyspace (5.1) |
| 42P01 | undefined_table | keyspace "orders" does not exist; table "user" does not exist; missing FROM-clause entry for table "x"; invalid reference to FROM-clause entry for table "users" | `open` (2.3); the host's keyspace operations (5.1); the SQL front end (13.4.1, 13.4.3) |
| 42702 | ambiguous_column | column reference "id" is ambiguous; ORDER BY "name" is ambiguous | the SQL front end (13.4.2, 13.4.3) |
| 42712 | duplicate_alias | table name "u" specified more than once | the SQL front end (13.4.3) |
| 42P07 | duplicate_table | keyspace "sessions" already exists; table "users" already exists | making a keyspace or table (5.1, 5.2) |
| 22P02 | invalid_text_representation | invalid input syntax for type int: "eight"; "g" is not a valid hexadecimal digit; invalid input syntax for type json: unexpected "}" at offset 9 | the SQL front end, reading a literal (13.4.1); `cast` from text (11.6); `json_scalar` (8.2.12) |
| 22007 | invalid_datetime_format | invalid input syntax for type timestamp: "soon" | the SQL front end (13.4.1); `cast` from text (11.6) |
| 22008 | datetime_field_overflow | date/time field value out of range: "2026-02-30" | the SQL front end (13.4.1); `cast` from text (11.6) |
| 42803 | grouping_error | column "users.name" must appear in the GROUP BY clause or be used in an aggregate function; aggregate functions are not allowed in WHERE; aggregate function calls cannot be nested | the SQL front end (13.4.2) |
| 42P10 | invalid_column_reference | ORDER BY position 3 is not in select list | the SQL front end (13.4.2) |
| 55000 | object_not_in_prerequisite_state | a sorter takes no pairs once it has been read; a hash table takes no pairs once it has been probed; a group table takes no rows once it has been read | `put` (2.3.1, 2.3.2), `group` (2.3.5) |
| P0001 | raise_exception | (a user's own error, raised with `fail`) | `fail` (8.2.1) |
| 42601 | syntax_error | syntax error at or near "users"; syntax error at end of input; unterminated quoted string at or near "'Pune"; INSERT has more expressions than target columns | the SQL front end (13.4.1) |
| 42701 | duplicate_column | column "a" specified more than once | `CREATE TABLE`, `INSERT` (13.4.1) |
| 42703 | undefined_column | column "nmae" does not exist | the SQL front end (13.4.1) |
| 42704 | undefined_object | type "money" does not exist | `CREATE TABLE`, casts (13.4.1) |
| 42809 | wrong_object_type | "sessions" is a keyspace, not a table; "users_city" is an index, not a table; c1 is a sorter, and seek_ge is not a sorter's; c2 is a hash table, and first is not a hash table's; "posts_columns" is the column copy of table "posts", not a table; c0 is a column cursor, and key is not a column cursor's; c0 is a group table, and value is not a group table's | the SQL front end (13.4.1, 5.7); the verifier, sorters, hash tables and column cursors (2.3.1, 2.3.2, 2.3.4); `col_put` (8.2.15) |
| 42P02 | undefined_parameter | there is no parameter $0 | the SQL lexer (13.4.1) |
| 42P16 | invalid_table_definition | multiple primary keys for table "t" are not allowed (chapter 13 also: table "t" has no primary key) | `CREATE TABLE`, `ALTER TABLE ... ADD PRIMARY KEY` (5.2, 13.4.9) |
| 428C9 | generated_always | column "rowid" is the hidden key of a table without a primary key: only INSERT gives it a value | `INSERT`, `UPDATE` of a rowid table (5.2) |
| 25P02 | in_failed_sql_transaction | current transaction is aborted, commands ignored until end of transaction block | a failed transaction block (12.7) |
| 22P02 | invalid_text_representation | invalid input syntax for type bigint: "1.5" | a server's Bind (13.7) |
| 53300 | too_many_connections | sorry, too many clients already | a server's startup (13.7) |
| 42P18 | indeterminate_datatype | could not determine data type of parameter $1 | the SQL front end (13.4.1) |
| 42P13 | invalid_function_definition | a jump back to instruction 3 must be a cursor step (next, prev) or a counted loop (loop); fail raises one of 23502, ..., not '42000' | the verifier's loop rules (10.6); `fail` (8.2.1) |
| 40001 | serialization_failure | could not serialize access due to concurrent update | a stale snapshot that writes (12.3) |
| 42804 | datatype_mismatch | r0 is int, the value is text; argument of and must be bool, not int | any register write (2.2), logic (11.2) |
| 42846 | cannot_coerce | cannot cast type bool to int | `cast` (11.6) |
| 42883 | undefined_function | operator does not exist: int + float; function length(int) does not exist; function strlen(text) does not exist | arithmetic, text (8.2.4, 8.2.5); the SQL front end (13.4.1) |
| 54000 | program_limit_exceeded | key of 523 bytes is over the limit of 512; the run used up its fuel of 100000 instructions; the program needs more than 16777216 units of verification work; at most 64 tables in a join; plugin spin.wasm used up its fuel of 10000000 | `make_key`, `make_row`, `put`, `insert` (3.5); any step (11.1); the verifier (10.2); a join of more than 64 tables (13.4.3); a plugin's fuel (13.8.2) |
| 55P03 | lock_not_available | database is locked: the writer lock is held elsewhere | `begin write` (12.5) |
| 58030 | io_error | could not sync the WAL: ...; sorter scratch file: ...; hash table scratch file: ...; (chapter 24) any read or write the platform refused; an earlier write or sync failed | `commit` (13.1.3); a sorter or hash table that spills (11.10); (chapter 24) any page read or write (13.1) |
| 38000 | external_routine_exception | plugin snoop.wasm stopped: wasm trap: out of bounds memory access, after 18122 fuel | a plugin that traps (13.8.2) |
| 39000 | external_routine_invocation_exception | plugin x.wasm: imports env.clock; a plugin may import nothing; plugin x.wasm: returned bytes ... outside its memory | loading a plugin, and its answer (13.8.1) |
| 53200 | out_of_memory | plugin hog.wasm asked for 1074987008 bytes of memory; its limit is 16777216 | a plugin's memory (13.8.2) |
| XX001 | data_corrupted | column: text is not UTF-8 at offset 3; (chapter 24) page 3: checksum mismatch | `column`, `key_column` (8.2.6); (chapter 24) a page that fails its checks when read (4.3, 4.11), also when a checkpoint copies it (4.9) |

PostgreSQL's message for an int8 overflow is "bigint out of range", after its type's name; platodb has one 64-bit
integer type, `int`, and says "integer out of range". (Chapter 13.) The SQL front end says "table" where PostgreSQL
says "relation", and names platodb's types (`int`, `float`) where PostgreSQL names its own (`integer`, `bigint`,
`double precision`).

## Appendix A.2 Opcode table
TODO: generated from 8.3.

## Appendix A.3 Changes by chapter
- Chapter 3: 2.1 (types), 3.1 (rows), 3.2 (keys), 3.5 (limits), 4.1, 4.2 (file header), 4.3 (page header and
  checksum), 4.13 (versions).
- Chapter 4: 13.1 (the VFS; page I/O and the page cache).
- Chapter 5: 4.2 (offset 56, kv root), 4.4 (B+tree pages), 4.5 (overflow pages), 4.6 (the free list).
- Chapter 6: 4.1 (the WAL beside the file), 4.8 (the write-ahead log), 4.9 (checkpoint), 4.10 (recovery), 4.11
  (`platodb check`), 12.4 (when a commit is durable), 13.1.1 (the write-back rule enforced).
- Chapter 7: 2.5 (transactions and snapshots), 4.7 (the lock region), 4.8.4 (marks; the index brought up to date),
  4.9 (the oldest-reader limit; restart only without readers), 12.1 (transaction model), 12.2 (snapshots), 12.3
  (serializable; 40001), 12.5 (processes, busy timeout), 13.1 (`try_lock`, `unlock`), 13.1.2 (locks per handle).
- Chapter 9: 1.4 (notation), 2.2 (registers), 2.3 (cursors), 2.7 (output), 6.1 to 6.7 (the program format and
  loading), 7.1 to 7.6 (platodb assembly, round-trip rule), 8.2.1 to 8.2.4 and 8.2.6 to 8.2.10 (the first 38
  instructions), 8.3 (opcode table), 11.1 (the interpreter model).
- Chapter 10: 2.1.4 (NaN in registers), 2.8 (errors), 3.1 (row vectors in the suite), 3.5 (limits on keys and
  rows a program makes), 8.2.2 to 8.2.6 and 8.2.13 (13 instructions: `cast`, `and`, `or`, `not`, `is_distinct`,
  `mul`, `div`, `rem`, `neg`, `length`, `lower_ascii`, `now`, `random`), 8.3, 11.2 to 11.9 (NULL, comparison,
  collation, arithmetic, casts, text, errors, determinism), 13.2 (clock and randomness), 14.1 to 14.3 and 14.6
  (the conformance suite), A.1 (error codes).
- Chapter 11: 2.2 (types proven), 2.3 (the hole a deleted key leaves), 2.6 (activations), 4.2 (offset 40, the
  catalog root), 4.11 (the catalog checked), 5.8 (stored programs), 6.3, 8.2.1 and 8.3 (`loop`, 0x06), 10.1 to 10.8
  (verification), 11.1 and 11.10 (fuel), 13.2.3 (the host's fuel), 14.2 (rejections in the suite), A.1 (42P13,
  54000).
- Chapter 12: 2.3 (cursors resolved by name at `begin`; 42P01), 2.4 (keyspace names; `kv` and `catalog` built
  in), 4.2 (offsets 40 and 56), 4.11 (every keyspace checked), 4.13 (keyspaces keep R = 1, W = 1), 5.1 (the
  catalog), 5.4 (key-value spaces and requests), 5.8, 6.4 and 6.7 (keyspace names in programs), 7 (`.cursor`),
  8.2.8 (23505 names the keyspace), 8.2.9 (`kv` made only when used), 10.4 (access rights; 42501), 10.7, 10.8,
  13.3 (the embedding API), 13.4 (front ends), 14.2 and 14.6 (`kv/*.kv` scripts), A.1 (42501, 42602, 42939, 42P01,
  42P07).
- Chapter 13: 2.6 (no calls yet; TODO moved to chapter 15), 2.7 (results; a run stops at each `emit`), 5.1 and 5.2
  (tables: the definition in the catalog entry), 5.8, 6.1, 6.6 and 6.7 (section 6, results), 7.2 (`.result`), 10.3
  (`emit` against the results), 11.6 (text literals read at compile time; casts from text TODO(ch14)), 11.7, 13.3
  (a streaming `step`, `columns()`, one run at a time, `create_table`), 13.4.1 (the SQL front end), 14.2 and 14.6
  (`sql/*.sql` cases, `--sql`), A.1 (22P02, 22007, 22008, 25001, 42601, 42701, 42703, 42704, 42809, 42P02, 42P16,
  42P18).
- Chapter 14: 2.3.1 (sorters), 5.2 (NOT NULL; primary key columns are NOT NULL; rowid tables TODO(ch15)), 5.3
  (secondary indexes: layout, unique indexes and NULLs, upkeep, `platodb check`), 6.4 and 7.2 (cursor mode 2,
  `.sorter`), 8.2.1 (`fail`), 8.2.2 and 11.6 (`cast` from text at run time), 8.2.5 and 11.7 (`concat`,
  `starts_with`, `like`), 8.2.6 (`desc_key`), 8.2.7 and 8.2.11 (sorters as cursors), 8.3 (six opcodes), 9.1 and 9.2
  (intrinsics; `index_seek` and its reference program), 10.4 (sorters, `index_seek`, `fail`), 11.10 (sort memory,
  runs and the merge), 13.2.4 (sort memory and scratch files), 13.3 (indexes, sort memory, reference intrinsics,
  page fetches, the schema version), 13.4.2 (access paths, UPDATE, DELETE, INSERT ... SELECT, constraints, ORDER
  BY, LIMIT, GROUP BY, aggregates, `||`, LIKE, BETWEEN, IN), 14.2 (index and sort output; the suite's sort memory),
  14.5 (intrinsic equivalence), 14.6 (`--vm`, `--slt`), A.1 (0A000, 21000, 2201W, 2201X, 23502, 23514, 42803,
  42P10, 55000, P0001; 22P02, 22007, 22008 from `cast`; 42809 for sorters).
- Chapter 15: 2.3.2 (hash tables), 2.6 (joins are one program; calls TODO(ch18)), 5.2 (rowid tables
  TODO(ch24)), 5.8 (statistics are a table; triggers TODO(ch25)), 6.4 and 7.2 (cursor mode 3, `.hash`), 8.2.7
  (ranges by `seek_ge`; no `seek_gt`, `seek_lt`), 8.2.11 and 8.3 (`next_batch`, 0x3b), 10.4 and 10.6 (hash tables;
  `next_batch` as a cursor step), 11.10 (hash memory and batches), 13.2.4 (scratch files for hash tables), 13.3
  (`analyze`, `set_join_methods`, PLATODB_DISABLE; schema cookie TODO(ch20)), 13.4.2 (subqueries TODO(ch18), top-N
  and hash aggregation TODO(ch19); the 0A000 message for a subquery), 13.4.3 (joins, `ANALYZE` and
  `platodb_stat`, selectivity, the cost model, access paths with ranges, join order and methods, `EXPLAIN QUERY
  PLAN`, `EXPLAIN ANALYZE`), A.1 (0A000 for outer joins and `USING`, 42702, 42712, 42P01, 54000, 55000 and 42809
  for hash tables).
- Chapter 16: 2.1.8 (`json`), 2.1.10 (key tag 0x40), 2.2 (json registers), 2.3.3 (item cursors), 3.1 (row type
  8), 3.2.1 (key tag 0x40), 3.3 (the document encoding and its text), 3.5 (nesting and path limits), 5.5
  (collections and path indexes), 6.4 and 7.2 (cursor mode 4, `.items`), 7.1 (`json'...'`), 8.2.12 and 8.3
  (`json_path`, `json_one`, `json_scalar`, `json_wrap`, 0x68 to 0x6b), 10.3 (their types), 11.6 (casts to and from
  json), 11.10 (items from paths), 11.11 (SQL/JSON paths), 13.4.4 (`CREATE COLLECTION`, the json type in SQL,
  `JSON_VALUE`, `JSON_QUERY`, `JSON_EXISTS`, `JSON_TABLE`, path indexes as virtual columns, their statistics), A.1
  (2203A, 2203C, 22033, 22034, 22039, 2203F, 22P03, 54001; 0A000, 22P02 for documents).
- Chapter 17: 5.6 (property graphs over tables, adjacency keyspaces both ways, `platodb_graph`), 5.8 (graph
  definitions are rows), 8.2.14 and 8.3 (`expand`, 0x71), 9.3 (`expand` and its reference program), 10.6 (no
  static bound with `expand`), 11.10 (fuel per edge; edges expanded), 13.4.5 (`CREATE PROPERTY GRAPH`, `CREATE
  GRAPH`, `DROP PROPERTY GRAPH`, `GRAPH_TABLE` with fixed and bounded quantified patterns, the walk's program and
  plan lines), 14.5 (`vm/*.pasm` run expanded; `expand` cases), A.1 (0A000, 42704, 42712, 42P07, 42809 for
  graphs).
- Chapter 18: 2.6 (linked requests need no calls; `call` and `return` TODO(ch25)), 8.2.1 (`call`, `return`
  TODO(ch25)), 12.6 (cross-model transactions: one snapshot, all or nothing, two requests two snapshots; BEGIN and
  COMMIT across round trips TODO(ch22)), 13.3 (`prepare_transaction`), 13.4.2 (subqueries TODO(ch24)), 13.4.5 (the
  walk's loops placed by the planner), 13.4.6 (walks in the planner: ends, estimate, driven and own access paths,
  plan lines), 13.4.7 (linking), A.1 (0A000 for linking).
- Chapter 19: 2.3.4 (column cursors), 3.4 (chunk encodings), 4.11 (copies checked), 5.7 (column copies: groups,
  headers, zone maps, upkeep, layouts), 6.4 and 7.2 (cursor mode 5, `columns`), 8.2.15 and 8.3 (fifteen column
  instructions, 0x74 to 0x89), 9.4 (vectorized instructions and the rule that replaces a reference program), 10.4 to
  10.6 (column cursor states, writes, no static bound), 11.10 (fuel per value; column counts), 13.3
  (`set_column_scans`, `set_layout_policy`, `set_default_columnar`, `take_notices`, `policy_page_fetches`,
  PLATODB_COLUMNS, `platodb columns`), 13.4.8 (layouts, column scans, the policy), 14.5 (every SQL case on column
  copies), A.1 (22023; 42809 and 42P13 for column copies). Left for chapter 23: hash aggregation, a top-N sort, a
  merge in several passes, `delete_range`.
- Chapter 20: 4.12 (export and import; the same bytes from the same statements), 12.4 (sync modes in a browser;
  the IndexedDB fallback), 12.5 (one connection for every tab: Web Locks, a leader, followers over a
  BroadcastChannel, requests sent again), 13.1 and 13.1.4 (the browser's VFS: OPFS synchronous access handles, the
  module's imports and exports, the IndexedDB fallback), 13.2.3 (the browser's host; no clock outside the host),
  13.3 (one connection, so no schema cookie is needed in a browser; TODO moved to chapter 21), 14.3
  (`wasm32-unknown-unknown` in three browsers).
- Chapter 21: 4.12 (export as a snapshot, import checked first, from the CLI, the shell and the C ABI), 4.13 (the
  same refusal from every door; 25006 for a read-only file; `debug version`), 6.6 and 13.3 (source text for
  Describe, several statements in progress and the schema cookie moved to chapter 22), 13.3.1 (the C ABI), 14.4
  (file interchange cases), A.1 (25006 for a read-only file).
- Chapter 22: 5.2 (rowid tables; ADD PRIMARY KEY), 6.6 (no source text in a program; Describe answers from the
  registers), 12.3 (no new level; ISOLATION LEVEL accepted; where PostgreSQL clients see a difference), 12.4 (group
  commit), 12.5 (connections of one process wake each other), 12.6 and 12.7 (transaction blocks; 25P02), 13.3 (one
  run per connection stays; the catalog check instead of a schema cookie; `block`, `transaction`, `wal_stats`,
  `Stats.written`), 13.4.9 (the SQL pgbench sends: DROP IF EXISTS, char(n), WITH (fillfactor), TRUNCATE,
  generate_series, ADD PRIMARY KEY, CURRENT_TIMESTAMP), 13.7 (the PostgreSQL wire protocol), A.1 (22P02, 25P02,
  428C9, 53300; 23502 and 23505 for ADD PRIMARY KEY).
- Chapter 23: 2.3.1 (top-N sorters), 2.3.5 (group tables), 6.4 and 7.2 (cursor mode 6, `.group`; `.sorter cN top
  N`), 8.2.7 (no `delete_range`), 8.2.11 and 8.3 (`group`, 0x3c), 10.4 (group tables), 11.10 (one merge pass; no
  spilling for top-N sorters and group tables; fuel a block at a time), 13.3 (`set_sort_methods`,
  `set_always_group_tables`, PLATODB_DISABLE `hashagg` and `topn`, `Stats.grouped`, `group_probes`,
  `groups_made`, `sort_dropped`, `compiled`, `entries`), 13.4.2 (hash aggregation and top-N in the planner), 13.6
  (the JIT contract), A.1 (55000 and 42809 for group tables).
- Chapter 24: 2.6 and 13.4.2 (subqueries stay 0A000), 4.9 (a checkpoint checks each page before it copies it),
  13.4.2 (no float column from an index key outside the primary key; GROUP BY positions; 42601 for other
  constants), 14.2 (`sql/found.sql`), 14.6 (`--slt` counts failures by SQLSTATE and message, and knows `halt`), 14.7
  (testing beyond the suite: random SQL with TLP, NoREC and LIMIT, the differential test, the deterministic
  simulation, the isolation model, fuzzing, properties, sqllogictest at scale; `ALL` reserved and accepted), A.1
  (58030 for every refused read or write, XX001 for every page that fails its checks; before, these errors had no
  SQLSTATE).
- Chapter 25: 13.8 (plugins: the ABI, limits, what a plugin sees and may touch), 2.6, 4.11, 5.8, 8.2.1 and 8.2.13
  (calls between programs, more checks in `platodb check`, triggers and check functions, and host calls by name are
  not in this edition), A.1 (38000, 39000, 42501, 53200; 54000 for a plugin's fuel).
