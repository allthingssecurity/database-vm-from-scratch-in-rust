//! Chapter 21: the C ABI. Every function here is `extern "C"` with an
//! unmangled name, so a C compiler, Python's ctypes or any language with
//! a foreign function interface can call platodb's library as it calls
//! SQLite's: open, prepare, bind, step, column, finalize, close. cbindgen
//! writes `platodb.h` from this file.
//!
//! The rules C cannot see, and that this module keeps by hand:
//!
//! - Handles are pointers to Rust objects in boxes. `pdb_open` and
//!   `pdb_prepare` hand them out; `pdb_close` and `pdb_finalize` take them
//!   back. A handle is used after it is freed only by a caller's bug.
//! - A statement borrows its database. Rust checks that at compile time;
//!   here a count does: `pdb_close` refuses (PDB_BUSY) while a statement
//!   of the database is not finalized, as `sqlite3_close` does.
//! - One thread at a time per database and its statements. The library
//!   takes no lock; a caller that shares a handle between threads must.
//! - No panic crosses the boundary: every call runs inside
//!   `catch_unwind`, and a panic (a bug in platodb) becomes PDB_ERROR with
//!   SQLSTATE XX000.
//! - Strings in are NUL-terminated UTF-8; strings out live until the next
//!   call on the same handle that changes them (`pdb_step`, `pdb_reset`,
//!   `pdb_finalize`, or the next failed call for `pdb_errmsg`).
//!
//! Return codes copy SQLite's numbers, so a C programmer reads them at
//! once: 0 ok, 1 error, 5 busy, 21 misuse, 100 a row, 101 done.
#![allow(non_camel_case_types)]

use crate::{Database, Error, Source, Statement, Value, script};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

pub const PDB_OK: c_int = 0;
pub const PDB_ERROR: c_int = 1;
pub const PDB_BUSY: c_int = 5;
pub const PDB_MISUSE: c_int = 21;
pub const PDB_ROW: c_int = 100;
pub const PDB_DONE: c_int = 101;

/// The type of a value in a row (`pdb_column_type`), spec 2.1.
pub const PDB_NULL: c_int = 0;
pub const PDB_BOOL: c_int = 1;
pub const PDB_INT: c_int = 2;
pub const PDB_FLOAT: c_int = 3;
pub const PDB_TEXT: c_int = 4;
pub const PDB_BYTES: c_int = 5;
pub const PDB_TIMESTAMP: c_int = 6;
pub const PDB_JSON: c_int = 7;

/// Raised whenever a function's signature or meaning changes, so a
/// binding can refuse a library it was not written for.
pub const PDB_ABI_VERSION: c_int = 1;

/// An open database: what `pdb_open` returns.
pub struct pdb_db {
    db: Database,
    /// Statements prepared and not finalized: `pdb_close` waits for 0.
    statements: Cell<usize>,
    error: RefCell<Failure>,
}

/// A prepared statement: what `pdb_prepare` returns.
pub struct pdb_stmt {
    /// Borrows `*db`; 'static is a promise this module keeps with the
    /// count in `pdb_db`, not one the compiler checks.
    st: Statement<'static>,
    db: *const pdb_db,
    names: Vec<CString>,
    /// The current row's values as text, made when asked for.
    text: Vec<Option<Vec<u8>>>,
}

/// The last failure: its message and its SQLSTATE (empty if none).
#[derive(Default)]
struct Failure {
    message: CString,
    sqlstate: CString,
}

thread_local! {
    /// Failures of calls that have no database to keep them in:
    /// `pdb_open`, `pdb_export`, `pdb_import`. `pdb_errmsg(NULL)` reads it.
    static LAST: RefCell<Failure> = RefCell::default();
}

fn c_string(s: impl Into<Vec<u8>>) -> CString {
    let mut b: Vec<u8> = s.into();
    b.retain(|&c| c != 0);
    CString::new(b).expect("no NUL left")
}

fn failure(e: &Error) -> Failure {
    Failure {
        message: c_string(e.to_string()),
        sqlstate: c_string(e.code().unwrap_or("")),
    }
}

/// Keeps the failure where `pdb_errmsg` finds it and returns `code`.
fn fail(db: Option<&pdb_db>, f: Failure, code: c_int) -> c_int {
    match db {
        Some(db) => *db.error.borrow_mut() = f,
        None => LAST.with(|l| *l.borrow_mut() = f),
    }
    code
}

fn misuse(db: Option<&pdb_db>, what: &str) -> c_int {
    let f = Failure {
        message: c_string(format!("misuse: {what}")),
        sqlstate: CString::default(),
    };
    fail(db, f, PDB_MISUSE)
}

/// Runs `f`, turning a panic into PDB_ERROR (XX000) for `db`.
fn guard(db: Option<&pdb_db>, f: impl FnOnce() -> c_int) -> c_int {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(code) => code,
        Err(p) => {
            let what = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            let f = Failure {
                message: c_string(format!("platodb bug: panicked: {what}")),
                sqlstate: c_string("XX000"),
            };
            fail(db, f, PDB_ERROR)
        }
    }
}

/// A NUL-terminated UTF-8 string from C, or None.
///
/// # Safety
/// `p` is null or points to a NUL-terminated string that stays valid
/// for the call.
unsafe fn text_in<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller promises a valid NUL-terminated string.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// `PDB_ABI_VERSION` of this library.
#[unsafe(no_mangle)]
pub extern "C" fn pdb_abi_version() -> c_int {
    PDB_ABI_VERSION
}

/// The library's version, as `platodb --version` prints it ("0.1.0").
#[unsafe(no_mangle)]
pub extern "C" fn pdb_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

/// Opens the database file `path`, creating it if there is none, and
/// stores the handle in `*out` (NULL on failure: `pdb_errmsg(NULL)`).
///
/// # Safety
/// `path` is a NUL-terminated string; `out` points to writable memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_open(
    path: *const c_char,
    out: *mut *mut pdb_db,
) -> c_int {
    if out.is_null() {
        return misuse(None, "pdb_open: out is NULL");
    }
    // SAFETY: checked non-null; the caller gives writable memory.
    unsafe { *out = std::ptr::null_mut() };
    // SAFETY: the caller's promise about `path`.
    let Some(path) = (unsafe { text_in(path) }) else {
        return misuse(None, "pdb_open: path is NULL or not UTF-8");
    };
    guard(None, || match Database::open(Path::new(path)) {
        Ok(db) => {
            let h = Box::new(pdb_db {
                db,
                statements: Cell::new(0),
                error: RefCell::default(),
            });
            // SAFETY: as above.
            unsafe { *out = Box::into_raw(h) };
            PDB_OK
        }
        Err(e) => fail(None, failure(&e), PDB_ERROR),
    })
}

/// Closes the database (a checkpoint if it wrote) and frees the handle.
/// PDB_BUSY, and nothing freed, while one of its statements is not
/// finalized. NULL is a no-op.
///
/// # Safety
/// `db` is NULL or a handle from `pdb_open` not yet closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_close(db: *mut pdb_db) -> c_int {
    if db.is_null() {
        return PDB_OK;
    }
    // SAFETY: a live handle from pdb_open, the caller's promise.
    let h = unsafe { &*db };
    let n = h.statements.get();
    if n > 0 {
        let f = Failure {
            message: c_string(format!(
                "{n} statement(s) not finalized: finalize them first"
            )),
            sqlstate: CString::default(),
        };
        return fail(Some(h), f, PDB_BUSY);
    }
    // SAFETY: made by Box::into_raw in pdb_open; no statement borrows it.
    let h = unsafe { Box::from_raw(db) };
    match catch_unwind(AssertUnwindSafe(|| h.db.close())) {
        Ok(Ok(())) => PDB_OK,
        Ok(Err(e)) => fail(None, failure(&e), PDB_ERROR),
        Err(_) => misuse(None, "pdb_close: panicked"),
    }
}

/// The message of the last failed call on `db` or its statements, or,
/// for NULL, of this thread's last failed `pdb_open`, `pdb_export` or
/// `pdb_import`. Empty if there was none.
///
/// # Safety
/// `db` is NULL or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_errmsg(db: *const pdb_db) -> *const c_char {
    if db.is_null() {
        return LAST.with(|l| l.borrow().message.as_ptr());
    }
    // SAFETY: a live handle, the caller's promise.
    unsafe { &*db }.error.borrow().message.as_ptr()
}

/// The SQLSTATE of that failure ("42P01"), or "" if it had none.
///
/// # Safety
/// `db` is NULL or a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_sqlstate(db: *const pdb_db) -> *const c_char {
    if db.is_null() {
        return LAST.with(|l| l.borrow().sqlstate.as_ptr());
    }
    // SAFETY: a live handle, the caller's promise.
    unsafe { &*db }.error.borrow().sqlstate.as_ptr()
}

/// Runs every statement of `sql` in order, rows discarded; stops at the
/// first that fails.
///
/// # Safety
/// `db` is a live handle; `sql` a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_exec(
    db: *mut pdb_db,
    sql: *const c_char,
) -> c_int {
    // SAFETY: the caller's promises.
    let (Some(h), Some(sql)) =
        (unsafe { db.as_ref() }, unsafe { text_in(sql) })
    else {
        return misuse(None, "pdb_exec: NULL handle or SQL");
    };
    guard(Some(h), || {
        let stmts = match platodb_sql::split(sql) {
            Ok(s) => s.into_iter().map(|(_, t)| t.to_string()).collect(),
            Err(_) => vec![sql.to_string()],
        };
        for s in stmts {
            if let Err(e) = h.db.exec(Source::sql(&s), &[], |_| {}) {
                return fail(Some(h), failure(&e), PDB_ERROR);
            }
        }
        PDB_OK
    })
}

/// Prepares one SQL statement: compiled, verified, ready to step.
///
/// # Safety
/// `db` is a live handle; `sql` a NUL-terminated string; `out` points to
/// writable memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_prepare(
    db: *mut pdb_db,
    sql: *const c_char,
    out: *mut *mut pdb_stmt,
) -> c_int {
    // SAFETY: the caller's promises.
    let (Some(h), Some(sql)) =
        (unsafe { db.as_ref() }, unsafe { text_in(sql) })
    else {
        return misuse(None, "pdb_prepare: NULL handle or SQL");
    };
    if out.is_null() {
        return misuse(Some(h), "pdb_prepare: out is NULL");
    }
    // SAFETY: checked non-null.
    unsafe { *out = std::ptr::null_mut() };
    // SAFETY: `h.db` lives in a box that pdb_close frees only when no
    // statement remains, so the borrow outlives every statement.
    let database: &'static Database = unsafe { &*(&h.db as *const Database) };
    guard(Some(h), || match database.prepare(Source::sql(sql)) {
        Ok(st) => {
            let names = st.columns().iter().map(|c| c_string(&*c.name));
            let s = Box::new(pdb_stmt {
                names: names.collect(),
                st,
                db,
                text: Vec::new(),
            });
            h.statements.set(h.statements.get() + 1);
            // SAFETY: checked non-null.
            unsafe { *out = Box::into_raw(s) };
            PDB_OK
        }
        Err(e) => fail(Some(h), failure(&e), PDB_ERROR),
    })
}

/// The statement and its database, or None for a NULL handle.
///
/// # Safety
/// `st` is NULL or a live statement handle.
unsafe fn handles<'a>(
    st: *mut pdb_stmt,
) -> Option<(&'a mut pdb_stmt, &'a pdb_db)> {
    // SAFETY: a live statement, whose database outlives it (pdb_close).
    let s = unsafe { st.as_mut() }?;
    // SAFETY: the same: s.db is the live database s was prepared on
    // (chapter 25's count found this block without its comment).
    let db = unsafe { &*s.db };
    Some((s, db))
}

/// Sets parameter `i` (from 1, as `$1` and SQLite's `?1`) to `v`.
///
/// # Safety
/// `st` is NULL or a live statement handle.
unsafe fn bind(st: *mut pdb_stmt, i: c_int, v: Value) -> c_int {
    // SAFETY: the caller's promise.
    let Some((s, db)) = (unsafe { handles(st) }) else {
        return misuse(None, "bind: NULL statement");
    };
    if i < 1 {
        return misuse(Some(db), "bind: parameters count from 1");
    }
    s.text.clear();
    guard(Some(db), || match s.st.bind(i as usize - 1, v) {
        Ok(()) => PDB_OK,
        Err(e) => fail(Some(db), failure(&e), PDB_ERROR),
    })
}

/// Parameter `i` (from 1) is NULL.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_null(st: *mut pdb_stmt, i: c_int) -> c_int {
    // SAFETY: the caller promises a live handle.
    unsafe { bind(st, i, Value::Null) }
}

/// Parameter `i` (from 1) is a bool: 0 false, else true.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_bool(
    st: *mut pdb_stmt,
    i: c_int,
    v: c_int,
) -> c_int {
    // SAFETY: the caller promises a live handle.
    unsafe { bind(st, i, Value::Bool(v != 0)) }
}

/// Parameter `i` (from 1) is an int.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_int64(
    st: *mut pdb_stmt,
    i: c_int,
    v: i64,
) -> c_int {
    // SAFETY: the caller promises a live handle.
    unsafe { bind(st, i, Value::Int(v)) }
}

/// Parameter `i` (from 1) is a float.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_double(
    st: *mut pdb_stmt,
    i: c_int,
    v: f64,
) -> c_int {
    // SAFETY: the caller promises a live handle.
    unsafe { bind(st, i, Value::Float(v)) }
}

/// A timestamp: microseconds since 1970-01-01 00:00:00 (spec 2.1).
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_timestamp(
    st: *mut pdb_stmt,
    i: c_int,
    micros: i64,
) -> c_int {
    // SAFETY: the caller promises a live handle.
    unsafe { bind(st, i, Value::Timestamp(micros)) }
}

/// `len` bytes of UTF-8 at `p`, copied.
///
/// # Safety
/// `st` is a live statement handle; `p` points to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_text(
    st: *mut pdb_stmt,
    i: c_int,
    p: *const c_char,
    len: usize,
) -> c_int {
    if p.is_null() {
        // SAFETY: the caller promises a live handle.
        return unsafe { bind(st, i, Value::Null) };
    }
    // SAFETY: the caller promises `len` readable bytes at `p`.
    let b = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) };
    match std::str::from_utf8(b) {
        // SAFETY: the caller promises a live handle.
        Ok(s) => unsafe { bind(st, i, Value::Text(s.to_string())) },
        // SAFETY: as for the other bind functions.
        Err(_) => match unsafe { handles(st) } {
            Some((_, db)) => misuse(Some(db), "pdb_bind_text: not UTF-8"),
            None => misuse(None, "pdb_bind_text: NULL statement"),
        },
    }
}

/// `len` bytes at `p`, copied, as a `bytes` value.
///
/// # Safety
/// `st` is a live statement handle; `p` points to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_bind_blob(
    st: *mut pdb_stmt,
    i: c_int,
    p: *const u8,
    len: usize,
) -> c_int {
    if p.is_null() {
        // SAFETY: the caller promises a live handle.
        return unsafe { bind(st, i, Value::Null) };
    }
    // SAFETY: the caller promises `len` readable bytes at `p`.
    let b = unsafe { std::slice::from_raw_parts(p, len) };
    // SAFETY: the caller promises a live handle.
    unsafe { bind(st, i, Value::Bytes(b.to_vec())) }
}

/// Runs the statement to its next row: PDB_ROW (read it with the
/// `pdb_column_*` functions), PDB_DONE, or PDB_ERROR.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_step(st: *mut pdb_stmt) -> c_int {
    // SAFETY: the caller's promise.
    let Some((s, db)) = (unsafe { handles(st) }) else {
        return misuse(None, "pdb_step: NULL statement");
    };
    s.text.clear();
    guard(Some(db), || match s.st.step() {
        Ok(true) => PDB_ROW,
        Ok(false) => PDB_DONE,
        Err(e) => fail(Some(db), failure(&e), PDB_ERROR),
    })
}

/// The number of result columns (for EXPLAIN, of the current row).
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_count(st: *mut pdb_stmt) -> c_int {
    // SAFETY: the caller's promise.
    match unsafe { handles(st) } {
        Some((s, _)) => s.names.len().max(s.st.row().len()) as c_int,
        None => 0,
    }
}

/// The name of result column `i` (from 0), or NULL.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_name(
    st: *mut pdb_stmt,
    i: c_int,
) -> *const c_char {
    // SAFETY: the caller's promise.
    match unsafe { handles(st) } {
        Some((s, _)) => usize::try_from(i)
            .ok()
            .and_then(|i| s.names.get(i))
            .map_or(std::ptr::null(), |n| n.as_ptr()),
        None => std::ptr::null(),
    }
}

/// Column `i` of the current row.
///
/// # Safety
/// `st` is NULL or a live statement handle; the value is used before
/// the statement steps, resets or is finalized.
unsafe fn value<'a>(st: *mut pdb_stmt, i: c_int) -> Option<&'a Value> {
    // SAFETY: the caller's promise.
    let (s, _) = unsafe { handles(st) }?;
    s.st.row().get(usize::try_from(i).ok()?)
}

/// The type of column `i` of the current row: PDB_NULL ... PDB_JSON.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_type(st: *mut pdb_stmt, i: c_int) -> c_int {
    // SAFETY: the caller promises a live handle.
    match unsafe { value(st, i) } {
        None | Some(Value::Null) => PDB_NULL,
        Some(Value::Bool(_)) => PDB_BOOL,
        Some(Value::Int(_)) => PDB_INT,
        Some(Value::Float(_)) => PDB_FLOAT,
        Some(Value::Text(_)) => PDB_TEXT,
        Some(Value::Bytes(_)) => PDB_BYTES,
        Some(Value::Timestamp(_)) => PDB_TIMESTAMP,
        Some(Value::Json(_)) => PDB_JSON,
    }
}

/// An int; a bool as 0 or 1; a timestamp as its microseconds; else 0.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_int64(st: *mut pdb_stmt, i: c_int) -> i64 {
    // SAFETY: the caller promises a live handle.
    match unsafe { value(st, i) } {
        Some(Value::Int(v) | Value::Timestamp(v)) => *v,
        Some(Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

/// A float; an int as the nearest double; else 0.0.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_double(st: *mut pdb_stmt, i: c_int) -> f64 {
    // SAFETY: the caller promises a live handle.
    match unsafe { value(st, i) } {
        Some(Value::Float(v)) => *v,
        Some(Value::Int(v)) => *v as f64,
        _ => 0.0,
    }
}

/// Column `i` as text (`platodb::script::plain`: text as it is, JSON
/// text, `2026-12-07 10:00:00`, numbers as literals), NUL-terminated,
/// with its length in bytes in `*len` if `len` is not NULL. NULL for a
/// NULL value. Valid until the next step, reset or finalize.
///
/// # Safety
/// `st` is a live statement handle; `len` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_text(
    st: *mut pdb_stmt,
    i: c_int,
    len: *mut usize,
) -> *const c_char {
    // SAFETY: the caller promises a live handle.
    let text = unsafe { value(st, i) }.and_then(script::plain);
    let Some(text) = text else {
        return std::ptr::null();
    };
    // SAFETY: the caller's promise; `value` returned Some, so st is live.
    let (s, _) = unsafe { handles(st) }.expect("live");
    let i = i as usize;
    if s.text.len() <= i {
        s.text.resize(i + 1, None);
    }
    if !len.is_null() {
        // SAFETY: checked non-null; the caller gives writable memory.
        unsafe { *len = text.len() };
    }
    let mut b = text.into_bytes();
    b.push(0);
    s.text[i].insert(b).as_ptr().cast()
}

/// The bytes of a `bytes` column, their count in `*len`; NULL otherwise.
///
/// # Safety
/// `st` is a live statement handle; `len` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_column_blob(
    st: *mut pdb_stmt,
    i: c_int,
    len: *mut usize,
) -> *const u8 {
    // SAFETY: the caller promises a live handle.
    let Some(Value::Bytes(b)) = (unsafe { value(st, i) }) else {
        return std::ptr::null();
    };
    if !len.is_null() {
        // SAFETY: checked non-null; the caller gives writable memory.
        unsafe { *len = b.len() };
    }
    b.as_ptr()
}

/// The changes the statement's run made so far (rows put or deleted).
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_changes(st: *mut pdb_stmt) -> i64 {
    // SAFETY: the caller's promise.
    match unsafe { handles(st) } {
        Some((s, _)) => s.st.stats().map_or(0, |x| x.changes as i64),
        None => 0,
    }
}

/// Ready to run again, with the same parameters; a run in the middle
/// rolls back.
///
/// # Safety
/// `st` is a live statement handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_reset(st: *mut pdb_stmt) -> c_int {
    // SAFETY: the caller's promise.
    let Some((s, db)) = (unsafe { handles(st) }) else {
        return misuse(None, "pdb_reset: NULL statement");
    };
    s.text.clear();
    guard(Some(db), || {
        s.st.reset();
        PDB_OK
    })
}

/// Frees the statement; a run in the middle rolls back. NULL is a no-op.
///
/// # Safety
/// `st` is NULL or a live statement handle, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_finalize(st: *mut pdb_stmt) -> c_int {
    if st.is_null() {
        return PDB_OK;
    }
    // SAFETY: made by Box::into_raw in pdb_prepare.
    let s = unsafe { Box::from_raw(st) };
    // SAFETY: the database outlives its statements (pdb_close).
    let db = unsafe { &*s.db };
    db.statements.set(db.statements.get() - 1);
    guard(Some(db), || {
        s.st.finalize();
        PDB_OK
    })
}

/// Chapter 18's transaction text: one request a line (`sql STATEMENT`,
/// or a key-value request such as `put sessions 'Qa' 7 ts:...`), linked
/// into one program and run in one transaction: all or nothing. The
/// changes made go to `*changes` if it is not NULL.
///
/// # Safety
/// `db` is a live handle; `requests` a NUL-terminated string; `changes`
/// NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_transaction(
    db: *mut pdb_db,
    requests: *const c_char,
    changes: *mut i64,
) -> c_int {
    // SAFETY: the caller's promises.
    let (Some(h), Some(text)) =
        (unsafe { db.as_ref() }, unsafe { text_in(requests) })
    else {
        return misuse(None, "pdb_transaction: NULL handle or text");
    };
    guard(Some(h), || {
        let reqs: Vec<Vec<String>> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("--"))
            .map(crate::kv::words)
            .collect();
        let mut out = script::Out::default();
        match script::txn(&h.db, &reqs, &mut out) {
            Ok(()) => {
                if !changes.is_null() {
                    let n = out.stats.map_or(0, |s| s.changes as i64);
                    // SAFETY: checked non-null.
                    unsafe { *changes = n };
                }
                PDB_OK
            }
            Err(e) => fail(Some(h), failure(&e), PDB_ERROR),
        }
    })
}

/// Writes the database file `path` to the new file `out`, as one file
/// (spec 4.12), from a snapshot: it may be open meanwhile.
///
/// # Safety
/// `path` and `out` are NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_export(
    path: *const c_char,
    out: *const c_char,
) -> c_int {
    // SAFETY: the caller's promises.
    let (Some(p), Some(o)) =
        (unsafe { text_in(path) }, unsafe { text_in(out) })
    else {
        return misuse(None, "pdb_export: NULL or non-UTF-8 path");
    };
    let opts = crate::Options::default();
    guard(None, || {
        match crate::files::export(p.as_ref(), o.as_ref(), opts) {
            Ok(_) => PDB_OK,
            Err(e) => fail(None, failure(&e), PDB_ERROR),
        }
    })
}

/// Replaces the database file `path` with the platodb file `from`, after
/// checking it; `path` must not be open.
///
/// # Safety
/// `path` and `from` are NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pdb_import(
    path: *const c_char,
    from: *const c_char,
) -> c_int {
    // SAFETY: the caller's promises.
    let (Some(p), Some(f)) =
        (unsafe { text_in(path) }, unsafe { text_in(from) })
    else {
        return misuse(None, "pdb_import: NULL or non-UTF-8 path");
    };
    let opts = crate::Options::default();
    guard(None, || {
        match crate::files::import(p.as_ref(), f.as_ref(), opts) {
            Ok(_) => PDB_OK,
            Err(e) => fail(None, failure(&e), PDB_ERROR),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn text(p: *const c_char) -> String {
        // SAFETY: a string the library just returned.
        unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string()
    }

    #[test]
    fn open_prepare_bind_step_close() {
        let dir = std::env::temp_dir()
            .join(format!("platodb-capi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = c(dir.join("c.db").to_str().unwrap());
        // SAFETY: the calls below follow the rules in the module's doc.
        unsafe {
            let mut db = std::ptr::null_mut();
            assert_eq!(pdb_open(path.as_ptr(), &mut db), PDB_OK);
            let ddl = c("CREATE TABLE t (id int, s text, PRIMARY KEY (id))");
            assert_eq!(pdb_exec(db, ddl.as_ptr()), PDB_OK);
            let mut st = std::ptr::null_mut();
            let ins = c("INSERT INTO t VALUES ($1, $2)");
            assert_eq!(pdb_prepare(db, ins.as_ptr(), &mut st), PDB_OK);
            assert_eq!(pdb_bind_int64(st, 1, 7), PDB_OK);
            assert_eq!(pdb_bind_text(st, 2, c"seven".as_ptr(), 5), PDB_OK);
            assert_eq!(pdb_step(st), PDB_DONE);
            assert_eq!(pdb_changes(st), 1);
            // A statement is still prepared: the database stays open.
            assert_eq!(pdb_close(db), PDB_BUSY);
            assert!(text(pdb_errmsg(db)).contains("not finalized"));
            assert_eq!(pdb_finalize(st), PDB_OK);
            let q = c("SELECT id, s FROM t");
            assert_eq!(pdb_prepare(db, q.as_ptr(), &mut st), PDB_OK);
            assert_eq!(text(pdb_column_name(st, 1)), "s");
            assert_eq!(pdb_step(st), PDB_ROW);
            assert_eq!(pdb_column_type(st, 0), PDB_INT);
            assert_eq!(pdb_column_int64(st, 0), 7);
            let mut n = 0;
            assert_eq!(text(pdb_column_text(st, 1, &mut n)), "seven");
            assert_eq!(n, 5);
            assert_eq!(pdb_step(st), PDB_DONE);
            assert_eq!(pdb_finalize(st), PDB_OK);
            let bad = c("SELECT * FROM nowhere");
            assert_eq!(pdb_prepare(db, bad.as_ptr(), &mut st), PDB_ERROR);
            assert!(st.is_null());
            assert_eq!(text(pdb_sqlstate(db)), "42P01");
            assert_eq!(pdb_close(db), PDB_OK);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failures_without_a_handle() {
        let mut db = std::ptr::null_mut();
        // SAFETY: valid strings and out pointer.
        unsafe {
            assert_eq!(pdb_open(std::ptr::null(), &mut db), PDB_MISUSE);
            let p = c("/no/such/folder/x.db");
            assert_eq!(pdb_open(p.as_ptr(), &mut db), PDB_ERROR);
            assert!(db.is_null());
            assert!(!text(pdb_errmsg(std::ptr::null())).is_empty());
        }
        assert_eq!(pdb_abi_version(), 1);
        assert_eq!(text(pdb_version()), env!("CARGO_PKG_VERSION"));
    }
}
