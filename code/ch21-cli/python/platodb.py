"""platodb for Python (chapter 21): a binding over the C ABI, with ctypes.

ctypes is part of Python: it loads a shared library and calls its C
functions, given their argument and return types. This module declares
the functions of platodb.h it uses and wraps them in Python objects, so
a program never sees a pointer:

    import platodb
    with platodb.connect("social.db") as db:
        for row in db.execute("SELECT id, name FROM users WHERE city = $1",
                              ["Pune"]):
            print(row)

    db.transaction([platodb.sql("INSERT INTO users VALUES (...)"),
                    platodb.put("sessions", "Qa", 7, expires)])

Values come back as Python values: int, float, str, bool, bytes, None,
datetime.datetime (UTC, without a time zone) for a timestamp, and the
JSON text (str) for a document. The library is found from PLATODB_LIB, or
in ../lib next to this file (the layout of a release archive).
"""

import ctypes
import datetime
import math
import os
import sys
import threading

ABI_VERSION = 1  # the PDB_ABI_VERSION this module was written for

OK, ERROR, BUSY, MISUSE, ROW, DONE = 0, 1, 5, 21, 100, 101
NULL, BOOL, INT, FLOAT, TEXT, BYTES, TIMESTAMP, JSON = range(8)
EPOCH = datetime.datetime(1970, 1, 1)


class Error(Exception):
    """A platodb error, with its SQLSTATE ("42P01") or "" in .sqlstate."""

    def __init__(self, message, sqlstate=""):
        super().__init__(message)
        self.sqlstate = sqlstate


def _library_path():
    if os.environ.get("PLATODB_LIB"):
        return os.environ["PLATODB_LIB"]
    name = {"darwin": "libplatodb.dylib", "win32": "platodb.dll"}.get(
        sys.platform, "libplatodb.so")
    here = os.path.dirname(os.path.abspath(__file__))
    return os.path.join(here, "..", "lib", name)


def _load():
    lib = ctypes.CDLL(_library_path())
    P, I, S = ctypes.c_void_p, ctypes.c_int, ctypes.c_char_p
    I64, SZ = ctypes.c_int64, ctypes.c_size_t
    sig = {
        "pdb_abi_version": ([], I),
        "pdb_version": ([], S),
        "pdb_open": ([S, ctypes.POINTER(P)], I),
        "pdb_close": ([P], I),
        "pdb_errmsg": ([P], S),
        "pdb_sqlstate": ([P], S),
        "pdb_prepare": ([P, S, ctypes.POINTER(P)], I),
        "pdb_bind_null": ([P, I], I),
        "pdb_bind_bool": ([P, I, I], I),
        "pdb_bind_int64": ([P, I, I64], I),
        "pdb_bind_double": ([P, I, ctypes.c_double], I),
        "pdb_bind_timestamp": ([P, I, I64], I),
        "pdb_bind_text": ([P, I, S, SZ], I),
        "pdb_bind_blob": ([P, I, S, SZ], I),
        "pdb_step": ([P], I),
        "pdb_column_count": ([P], I),
        "pdb_column_name": ([P, I], S),
        "pdb_column_type": ([P, I], I),
        "pdb_column_int64": ([P, I], I64),
        "pdb_column_double": ([P, I], ctypes.c_double),
        "pdb_column_text": ([P, I, ctypes.POINTER(SZ)], P),
        "pdb_column_blob": ([P, I, ctypes.POINTER(SZ)], P),
        "pdb_changes": ([P], I64),
        "pdb_finalize": ([P], I),
        "pdb_transaction": ([P, S, ctypes.POINTER(I64)], I),
        "pdb_export": ([S, S], I),
        "pdb_import": ([S, S], I),
    }
    for name, (args, res) in sig.items():
        f = getattr(lib, name)
        f.argtypes, f.restype = args, res
    if lib.pdb_abi_version() != ABI_VERSION:
        raise ImportError(
            f"{_library_path()} speaks C ABI version "
            f"{lib.pdb_abi_version()}; this platodb.py speaks {ABI_VERSION}")
    return lib


_lib = _load()
version = _lib.pdb_version().decode()


def _error(db):
    return Error(_lib.pdb_errmsg(db).decode(), _lib.pdb_sqlstate(db).decode())


def connect(path):
    """Opens (or creates) the database file at path."""
    return Connection(path)


class Connection:
    def __init__(self, path):
        h = ctypes.c_void_p()
        if _lib.pdb_open(os.fsencode(path), ctypes.byref(h)) != OK:
            raise _error(None)
        self._h = h
        # One thread per connection: the library takes no lock (platodb.h).
        self._thread = threading.get_ident()

    def _handle(self):
        if self._h is None:
            raise Error("the connection is closed")
        if threading.get_ident() != self._thread:
            raise Error("a connection is used by the thread that opened it")
        return self._h

    def execute(self, sql, params=()):
        """Prepares one statement, binds params ($1, $2, ...) and returns a
        Cursor that runs it as its rows are read; a statement that returns
        no rows runs to its end here."""
        return Cursor(self, sql, params)

    def transaction(self, requests):
        """Runs requests (made with sql(), put(), delete()) as one
        transaction: all of them, or, if one fails, none. Returns the
        number of changes."""
        text = "\n".join(str(r) for r in requests)
        n = ctypes.c_int64()
        if _lib.pdb_transaction(self._handle(), text.encode(),
                                ctypes.byref(n)) != OK:
            raise _error(self._h)
        return n.value

    def close(self):
        if self._h is not None:
            if _lib.pdb_close(self._handle()) == BUSY:
                raise _error(self._h)
            self._h = None

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


class Cursor:
    def __init__(self, conn, sql, params):
        self._conn, self._db = conn, conn._handle()
        st = ctypes.c_void_p()
        if _lib.pdb_prepare(self._db, sql.encode(), ctypes.byref(st)) != OK:
            raise _error(self._db)
        self._st = st
        for i, v in enumerate(params, start=1):
            if _bind(st, i, v) != OK:
                self.close()
                raise _error(self._db)
        # The first step runs now, as Python's sqlite3 module does: a
        # statement that returns no rows is done when execute() returns.
        self._first = self._step()
        n = _lib.pdb_column_count(st) if self._st else 0
        names = [_lib.pdb_column_name(st, i) for i in range(n)]
        self.description = [((b or b"").decode(),) for b in names]

    @property
    def rowcount(self):
        """The changes the statement made (rows put or deleted)."""
        return _lib.pdb_changes(self._st) if self._st else self._changes

    def __iter__(self):
        return self

    def _step(self):
        """The next row, or None at the end (the statement is finalized)."""
        if self._st is None:
            return None
        rc = _lib.pdb_step(self._st)
        if rc == ROW:
            n = _lib.pdb_column_count(self._st)
            return tuple(_column(self._st, i) for i in range(n))
        err = _error(self._db) if rc != DONE else None
        self.close()
        if err:
            raise err
        return None

    def __next__(self):
        row, self._first = self._first or self._step(), None
        if row is None:
            raise StopIteration
        return row

    def fetchall(self):
        return list(self)

    def fetchone(self):
        return next(self, None)

    def close(self):
        if self._st is not None:
            self._changes = _lib.pdb_changes(self._st)
            _lib.pdb_finalize(self._st)
            self._st = None


def _bind(st, i, v):
    if v is None:
        return _lib.pdb_bind_null(st, i)
    if isinstance(v, bool):
        return _lib.pdb_bind_bool(st, i, int(v))
    if isinstance(v, int):
        return _lib.pdb_bind_int64(st, i, v)
    if isinstance(v, float):
        return _lib.pdb_bind_double(st, i, v)
    if isinstance(v, datetime.datetime):
        return _lib.pdb_bind_timestamp(st, i, _micros(v))
    if isinstance(v, (bytes, bytearray)):
        return _lib.pdb_bind_blob(st, i, bytes(v), len(v))
    b = str(v).encode()
    return _lib.pdb_bind_text(st, i, b, len(b))


def _column(st, i):
    t = _lib.pdb_column_type(st, i)
    if t == NULL:
        return None
    if t == BOOL:
        return _lib.pdb_column_int64(st, i) != 0
    if t == INT:
        return _lib.pdb_column_int64(st, i)
    if t == FLOAT:
        return _lib.pdb_column_double(st, i)
    if t == TIMESTAMP:
        us = _lib.pdb_column_int64(st, i)
        try:
            return EPOCH + datetime.timedelta(microseconds=us)
        except OverflowError:  # outside the years 1 to 9999
            return us
    n = ctypes.c_size_t()
    if t == BYTES:
        p = _lib.pdb_column_blob(st, i, ctypes.byref(n))
        return ctypes.string_at(p, n.value)
    p = _lib.pdb_column_text(st, i, ctypes.byref(n))  # TEXT and JSON
    return ctypes.string_at(p, n.value).decode()


def _micros(d):
    if d.tzinfo is not None:
        d = d.astimezone(datetime.timezone.utc).replace(tzinfo=None)
    delta = d - EPOCH
    return (delta.days * 86400 + delta.seconds) * 1000000 + delta.microseconds


# The builder (chapter 18's text form): each request is one line.

def literal(v):
    """A Python value as a platodb literal (spec 7.1)."""
    if v is None:
        return "NULL"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        if math.isnan(v):
            return "nan"
        return repr(v) if math.isfinite(v) else ("inf" if v > 0 else "-inf")
    if isinstance(v, datetime.datetime):
        return f"ts:{_micros(v)}"
    if isinstance(v, (bytes, bytearray)):
        return "x'" + bytes(v).hex() + "'"
    out = []
    for c in str(v):
        if c == "'":
            out.append("''")
        elif c == "\\":
            out.append("\\\\")
        elif ord(c) < 0x20 or c == "\x7f":
            out.append(f"\\x{ord(c):02x}")
        else:
            out.append(c)
    return "'" + "".join(out) + "'"


class Request(str):
    """One line of a transaction."""


def sql(statement):
    if "\n" in statement:
        raise Error("a statement in a transaction is one line")
    return Request("sql " + statement)


def put(keyspace, *values):
    return Request(" ".join(["put", keyspace] + [literal(v) for v in values]))


def delete(keyspace, *key):
    return Request(" ".join(["del", keyspace] + [literal(v) for v in key]))


def export_file(path, out):
    """Writes the database at path to the new file out (spec 4.12)."""
    if _lib.pdb_export(os.fsencode(path), os.fsencode(out)) != OK:
        raise _error(None)


def import_file(path, source):
    """Replaces the database at path, which must not be open, with the
    platodb file source, after checking it."""
    if _lib.pdb_import(os.fsencode(path), os.fsencode(source)) != OK:
        raise _error(None)
