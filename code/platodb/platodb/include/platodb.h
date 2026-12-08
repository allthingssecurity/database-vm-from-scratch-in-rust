/* platodb.h: the C ABI of platodb's library (chapter 21).
 * Written by cbindgen 0.29.4 from platodb/src/capi.rs; do not edit.
 * Link with -lplatodb. One thread at a time per pdb_db and its
 * statements; strings are NUL-terminated UTF-8. */

#ifndef PLATODB_H
#define PLATODB_H

#include <stddef.h>
#include <stdint.h>

#define PDB_OK 0

#define PDB_ERROR 1

#define PDB_BUSY 5

#define PDB_MISUSE 21

#define PDB_ROW 100

#define PDB_DONE 101

// The type of a value in a row (`pdb_column_type`), spec 2.1.
#define PDB_NULL 0

#define PDB_BOOL 1

#define PDB_INT 2

#define PDB_FLOAT 3

#define PDB_TEXT 4

#define PDB_BYTES 5

#define PDB_TIMESTAMP 6

#define PDB_JSON 7

// Raised whenever a function's signature or meaning changes, so a
// binding can refuse a library it was not written for.
#define PDB_ABI_VERSION 1

// An open database: what `pdb_open` returns.
typedef struct pdb_db pdb_db;

// A prepared statement: what `pdb_prepare` returns.
typedef struct pdb_stmt pdb_stmt;

// `PDB_ABI_VERSION` of this library.
int pdb_abi_version(void);

// The library's version, as `platodb --version` prints it ("0.1.0").
const char *pdb_version(void);

// Opens the database file `path`, creating it if there is none, and
// stores the handle in `*out` (NULL on failure: `pdb_errmsg(NULL)`).
//
// # Safety
// `path` is a NUL-terminated string; `out` points to writable memory.
int pdb_open(const char *path, struct pdb_db **out);

// Closes the database (a checkpoint if it wrote) and frees the handle.
// PDB_BUSY, and nothing freed, while one of its statements is not
// finalized. NULL is a no-op.
//
// # Safety
// `db` is NULL or a handle from `pdb_open` not yet closed.
int pdb_close(struct pdb_db *db);

// The message of the last failed call on `db` or its statements, or,
// for NULL, of this thread's last failed `pdb_open`, `pdb_export` or
// `pdb_import`. Empty if there was none.
//
// # Safety
// `db` is NULL or a live handle.
const char *pdb_errmsg(const struct pdb_db *db);

// The SQLSTATE of that failure ("42P01"), or "" if it had none.
//
// # Safety
// `db` is NULL or a live handle.
const char *pdb_sqlstate(const struct pdb_db *db);

// Runs every statement of `sql` in order, rows discarded; stops at the
// first that fails.
//
// # Safety
// `db` is a live handle; `sql` a NUL-terminated string.
int pdb_exec(struct pdb_db *db, const char *sql);

// Prepares one SQL statement: compiled, verified, ready to step.
//
// # Safety
// `db` is a live handle; `sql` a NUL-terminated string; `out` points to
// writable memory.
int pdb_prepare(struct pdb_db *db, const char *sql, struct pdb_stmt **out);

// Parameter `i` (from 1) is NULL.
//
// # Safety
// `st` is a live statement handle.
int pdb_bind_null(struct pdb_stmt *st, int i);

// Parameter `i` (from 1) is a bool: 0 false, else true.
//
// # Safety
// `st` is a live statement handle.
int pdb_bind_bool(struct pdb_stmt *st, int i, int v);

// Parameter `i` (from 1) is an int.
//
// # Safety
// `st` is a live statement handle.
int pdb_bind_int64(struct pdb_stmt *st, int i, int64_t v);

// Parameter `i` (from 1) is a float.
//
// # Safety
// `st` is a live statement handle.
int pdb_bind_double(struct pdb_stmt *st, int i, double v);

// A timestamp: microseconds since 1970-01-01 00:00:00 (spec 2.1).
//
// # Safety
// `st` is a live statement handle.
int pdb_bind_timestamp(struct pdb_stmt *st, int i, int64_t micros);

// `len` bytes of UTF-8 at `p`, copied.
//
// # Safety
// `st` is a live statement handle; `p` points to `len` readable bytes.
int pdb_bind_text(struct pdb_stmt *st, int i, const char *p, size_t len);

// `len` bytes at `p`, copied, as a `bytes` value.
//
// # Safety
// `st` is a live statement handle; `p` points to `len` readable bytes.
int pdb_bind_blob(struct pdb_stmt *st, int i, const uint8_t *p, size_t len);

// Runs the statement to its next row: PDB_ROW (read it with the
// `pdb_column_*` functions), PDB_DONE, or PDB_ERROR.
//
// # Safety
// `st` is a live statement handle.
int pdb_step(struct pdb_stmt *st);

// The number of result columns (for EXPLAIN, of the current row).
//
// # Safety
// `st` is a live statement handle.
int pdb_column_count(struct pdb_stmt *st);

// The name of result column `i` (from 0), or NULL.
//
// # Safety
// `st` is a live statement handle.
const char *pdb_column_name(struct pdb_stmt *st, int i);

// The type of column `i` of the current row: PDB_NULL ... PDB_JSON.
//
// # Safety
// `st` is a live statement handle.
int pdb_column_type(struct pdb_stmt *st, int i);

// An int; a bool as 0 or 1; a timestamp as its microseconds; else 0.
//
// # Safety
// `st` is a live statement handle.
int64_t pdb_column_int64(struct pdb_stmt *st, int i);

// A float; an int as the nearest double; else 0.0.
//
// # Safety
// `st` is a live statement handle.
double pdb_column_double(struct pdb_stmt *st, int i);

// Column `i` as text (`platodb::script::plain`: text as it is, JSON
// text, `2026-12-07 10:00:00`, numbers as literals), NUL-terminated,
// with its length in bytes in `*len` if `len` is not NULL. NULL for a
// NULL value. Valid until the next step, reset or finalize.
//
// # Safety
// `st` is a live statement handle; `len` is NULL or writable.
const char *pdb_column_text(struct pdb_stmt *st, int i, size_t *len);

// The bytes of a `bytes` column, their count in `*len`; NULL otherwise.
//
// # Safety
// `st` is a live statement handle; `len` is NULL or writable.
const uint8_t *pdb_column_blob(struct pdb_stmt *st, int i, size_t *len);

// The changes the statement's run made so far (rows put or deleted).
//
// # Safety
// `st` is a live statement handle.
int64_t pdb_changes(struct pdb_stmt *st);

// Ready to run again, with the same parameters; a run in the middle
// rolls back.
//
// # Safety
// `st` is a live statement handle.
int pdb_reset(struct pdb_stmt *st);

// Frees the statement; a run in the middle rolls back. NULL is a no-op.
//
// # Safety
// `st` is NULL or a live statement handle, not used again.
int pdb_finalize(struct pdb_stmt *st);

// Chapter 18's transaction text: one request a line (`sql STATEMENT`,
// or a key-value request such as `put sessions 'Qa' 7 ts:...`), linked
// into one program and run in one transaction: all or nothing. The
// changes made go to `*changes` if it is not NULL.
//
// # Safety
// `db` is a live handle; `requests` a NUL-terminated string; `changes`
// NULL or writable.
int pdb_transaction(struct pdb_db *db, const char *requests, int64_t *changes);

// Writes the database file `path` to the new file `out`, as one file
// (spec 4.12), from a snapshot: it may be open meanwhile.
//
// # Safety
// `path` and `out` are NUL-terminated strings.
int pdb_export(const char *path, const char *out);

// Replaces the database file `path` with the platodb file `from`, after
// checking it; `path` must not be open.
//
// # Safety
// `path` and `from` are NUL-terminated strings.
int pdb_import(const char *path, const char *from);

#endif  /* PLATODB_H */
