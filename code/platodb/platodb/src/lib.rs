//! platodb as a library (chapter 12). Two objects, as in SQLite's C API:
//! a `Database`, one open file, and a `Statement`, one prepared program.
//! Eight operations do almost everything: `open`, `prepare`, `bind`,
//! `step`, `column`, `finalize`, `close`, and `exec`, which is the other
//! six in one call.
//!
//! `prepare` takes a `Source`: a request of the key-value front end
//! (`kv`), platodb assembly, or the name of a stored program. Whatever
//! it is, it becomes a program, and the program is verified before the
//! statement exists; `step` runs it. A program has no other way in.
#![forbid(unsafe_code)]

pub mod kv;
pub mod script;

pub use kv::{Batch, Kv, KvOp, Scan, Schema, Start};
pub use platodb_format::Value;
pub use platodb_store::catalog::Keyspace;
pub use platodb_store::{Options, SyncMode};
pub use platodb_vm::program::{Program, Type};
pub use platodb_vm::{Fixed, Host, Stats};

use platodb_store::{OsVfs, Pager, StoreError, Vfs, catalog};
use platodb_vm::{Rejected, VerifiedProgram, VmError, stored};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Everything that can go wrong, with its SQLSTATE where it has one.
#[derive(Debug)]
pub enum Error {
    /// The file, the catalog or a transaction.
    Store(StoreError),
    /// A run that failed: the program's error, at an instruction.
    Vm(VmError),
    /// A program the verifier refused.
    Rejected(Rejected),
    /// A request or a program that does not compile.
    Usage(String),
}

impl Error {
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Error::Store(e) => e.sqlstate(),
            Error::Vm(e) => e.code,
            Error::Rejected(r) => Some(r.code),
            Error::Usage(_) => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Store(e) => match e.sqlstate() {
                Some(code) => write!(f, "error {code}: {e}"),
                None => write!(f, "{e}"),
            },
            Error::Vm(e) => write!(f, "{e}"),
            Error::Rejected(r) => write!(f, "{r}"),
            Error::Usage(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<StoreError> for Error {
    fn from(e: StoreError) -> Error {
        Error::Store(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What `prepare` compiles.
#[derive(Debug, Clone)]
pub enum Source {
    /// A key-value request (the builder or the text form).
    Kv(KvOp),
    /// A program in platodb assembly.
    Asm(String),
    /// A program stored in the database file (chapter 11).
    Stored(String),
}

impl Source {
    pub fn stored(name: &str) -> Source {
        Source::Stored(name.into())
    }
}

impl From<KvOp> for Source {
    fn from(op: KvOp) -> Source {
        Source::Kv(op)
    }
}

impl From<Scan> for Source {
    fn from(s: Scan) -> Source {
        Source::Kv(s.into())
    }
}

impl From<Batch> for Source {
    fn from(b: Batch) -> Source {
        Source::Kv(b.into())
    }
}

impl From<&str> for Source {
    fn from(asm: &str) -> Source {
        Source::Asm(asm.into())
    }
}

/// The host of a library user's runs (spec 13.2): the system clock, a
/// seed from the operating system, and fuel for 100,000,000 steps.
pub struct SystemHost;

impl Host for SystemHost {
    fn now(&mut self) -> i64 {
        let t = SystemTime::now().duration_since(UNIX_EPOCH);
        t.map_or(0, |d| d.as_micros() as i64)
    }

    fn seed(&mut self) -> u64 {
        RandomState::new().hash_one(0u8)
    }

    fn fuel(&mut self) -> u64 {
        100_000_000
    }
}

/// One open database file: SQLite's `sqlite3` object.
pub struct Database {
    pager: RefCell<Pager>,
    host: RefCell<Box<dyn Host>>,
}

impl Database {
    /// Opens a database file, creating it if there is none, with the
    /// default options and the system's host.
    pub fn open(path: impl AsRef<Path>) -> Result<Database> {
        Database::open_with(
            &OsVfs,
            path.as_ref(),
            Options::default(),
            Box::new(SystemHost),
        )
    }

    /// Opens (or creates) a database on any `Vfs`, with a host of the
    /// caller's: a `Fixed` one makes every run repeatable.
    pub fn open_with(
        vfs: &dyn Vfs,
        path: &Path,
        opts: Options,
        host: Box<dyn Host>,
    ) -> Result<Database> {
        let pager = if vfs.open(path, false).is_ok() {
            Pager::open(vfs, path, opts)?
        } else {
            Pager::create(vfs, path, opts)?
        };
        Ok(Database {
            pager: RefCell::new(pager),
            host: RefCell::new(host),
        })
    }

    /// Closes the file: a checkpoint if this connection wrote (chapter 6).
    pub fn close(self) -> Result<()> {
        Ok(self.pager.into_inner().close()?)
    }

    /// Runs `f` in a transaction of its own: committed if it succeeds,
    /// rolled back if not.
    fn txn<T>(
        &self,
        write: bool,
        f: impl FnOnce(&Pager) -> std::result::Result<T, StoreError>,
    ) -> Result<T> {
        let mut p = self.pager.borrow_mut();
        if write {
            p.begin_write()?;
        } else {
            p.begin()?;
        }
        match f(&p) {
            Ok(v) => {
                p.commit()?;
                Ok(v)
            }
            Err(e) => {
                p.rollback()?;
                Err(e.into())
            }
        }
    }

    /// Makes a keyspace with a schema: the types of its key's parts and
    /// of its value's columns (spec 5.1, 5.4).
    pub fn create_keyspace(
        &self,
        name: &str,
        key: &[Type],
        value: &[Type],
    ) -> Result<Keyspace> {
        if key.is_empty() {
            return Err(Error::Usage("a key has at least one part".into()));
        }
        let s = Schema {
            key: key.to_vec(),
            value: value.to_vec(),
        };
        let (k, v) = (s.key_text(), s.value_text());
        self.txn(true, |p| catalog::create(p, name, &k, &v))
    }

    /// Drops a keyspace; returns the pages its tree gave back.
    pub fn drop_keyspace(&self, name: &str) -> Result<u32> {
        self.txn(true, |p| catalog::drop(p, name))
    }

    pub fn keyspaces(&self) -> Result<Vec<Keyspace>> {
        self.txn(false, catalog::list)
    }

    /// The schema of a keyspace made with one.
    pub fn schema(&self, name: &str) -> Result<Schema> {
        let ks = self.txn(false, |p| catalog::require(p, name))?;
        match &ks.schema {
            Some((k, v)) => Schema::parse(k, v)
                .map_err(|e| Error::Usage(format!("keyspace \"{name}\": {e}"))),
            None => Err(Error::Usage(format!(
                "keyspace \"{name}\" has no schema; its keys and values \
                 are any (platodb kv FILE ...)"
            ))),
        }
    }

    /// The program a source compiles to, not yet verified.
    pub fn compile(&self, src: &Source) -> Result<Program> {
        match src {
            Source::Kv(op) => kv::compile(op, &mut |ks| self.schema(ks)),
            Source::Asm(text) => platodb_vm::assemble(text).map_err(|e| {
                Error::Usage(format!("line {}: {}", e.line, e.what))
            }),
            Source::Stored(name) => {
                let bytes = stored::fetch(&mut self.pager.borrow_mut(), name)?
                    .ok_or_else(|| {
                        Error::Usage(format!("no stored program '{name}'"))
                    })?;
                Program::decode(&bytes)
                    .map_err(|e| Error::Usage(format!("{name}: {e}")))
            }
        }
    }

    /// Compiles and verifies: SQLite's `sqlite3_prepare_v2`.
    pub fn prepare(&self, src: impl Into<Source>) -> Result<Statement<'_>> {
        let p = self.compile(&src.into())?;
        let prog = VerifiedProgram::new(p).map_err(Error::Rejected)?;
        let n = prog.program().regs.iter().filter(|r| r.param).count();
        Ok(Statement {
            db: self,
            prog,
            args: vec![Value::Null; n],
            rows: VecDeque::new(),
            row: Vec::new(),
            state: State::Ready,
        })
    }

    /// Prepares, binds, runs to the end and finalizes in one call. The
    /// rows go to `each`.
    pub fn exec(
        &self,
        src: impl Into<Source>,
        args: &[Value],
        mut each: impl FnMut(&[Value]),
    ) -> Result<Stats> {
        let mut st = self.prepare(src)?;
        st.bind_all(args)?;
        while st.step()? {
            each(st.row());
        }
        Ok(st.stats().unwrap_or_default())
    }

    /// The program a source becomes, in platodb assembly: EXPLAIN.
    pub fn explain(&self, src: impl Into<Source>) -> Result<String> {
        let st = self.prepare(src)?;
        Ok(platodb_vm::disassemble(st.program()))
    }

    /// Verifies a program and keeps it in the file under its name.
    pub fn store_program(&self, src: impl Into<Source>) -> Result<()> {
        let p = self.compile(&src.into())?;
        let v = platodb_vm::verify(&p).map_err(Error::Rejected)?;
        stored::store(&mut self.pager.borrow_mut(), &v)?;
        Ok(())
    }

    /// `get`: the value's columns under a key, if the key is there.
    pub fn get(&self, ks: &str, key: &[Value]) -> Result<Option<Vec<Value>>> {
        let mut st = self.prepare(Kv::get(ks))?;
        st.bind_all(key)?;
        Ok(if st.step()? {
            Some(st.row().to_vec())
        } else {
            None
        })
    }

    /// `put`: stores the value's columns under a key.
    pub fn put(&self, ks: &str, key: &[Value], value: &[Value]) -> Result<()> {
        let args: Vec<Value> = key.iter().chain(value).cloned().collect();
        self.exec(Kv::put(ks), &args, |_| {}).map(|_| ())
    }

    /// `delete`: true if the key was there.
    pub fn delete(&self, ks: &str, key: &[Value]) -> Result<bool> {
        self.exec(Kv::delete(ks), key, |_| {})
            .map(|s| s.changes > 0)
    }
}

enum State {
    /// Bound (or not yet), not yet run.
    Ready,
    /// Run; its rows are being handed out, and then this.
    Ran(std::result::Result<Stats, VmError>),
    Done(Stats),
}

/// One prepared program: SQLite's `sqlite3_stmt`. It borrows its
/// database, so it cannot outlive it; dropping it is `finalize`.
pub struct Statement<'db> {
    db: &'db Database,
    prog: VerifiedProgram,
    args: Vec<Value>,
    rows: VecDeque<Vec<Value>>,
    row: Vec<Value>,
    state: State,
}

impl Statement<'_> {
    pub fn program(&self) -> &Program {
        self.prog.program()
    }

    /// How many arguments the program takes.
    pub fn params(&self) -> usize {
        self.args.len()
    }

    /// Sets argument `i` (from 0) for the next run. Its type is checked
    /// when the run starts, against the parameter's register (spec 2.2).
    pub fn bind(&mut self, i: usize, v: Value) -> Result<()> {
        let n = self.args.len();
        let slot = self.args.get_mut(i).ok_or_else(|| {
            Error::Usage(format!("argument {i}: the program takes {n}"))
        })?;
        *slot = v;
        self.reset();
        Ok(())
    }

    pub fn bind_all(&mut self, vs: &[Value]) -> Result<()> {
        if vs.len() != self.args.len() {
            return Err(Error::Usage(format!(
                "the program takes {} arguments, found {}",
                self.args.len(),
                vs.len()
            )));
        }
        self.args = vs.to_vec();
        self.reset();
        Ok(())
    }

    /// The next row: true when one is ready for `column`, false when the
    /// program has ended. The first step runs the program to its end and
    /// keeps its rows (chapter 12 says why); a failed run hands out the
    /// rows it emitted before the error, then the error (spec 2.7).
    pub fn step(&mut self) -> Result<bool> {
        if let State::Ready = self.state {
            let mut rows = VecDeque::new();
            let r = {
                let mut pager = self.db.pager.borrow_mut();
                let mut host = self.db.host.borrow_mut();
                platodb_vm::run(
                    &self.prog.verified(),
                    &mut pager,
                    &self.args,
                    &mut **host,
                    false,
                    &mut |row: &[Value]| rows.push_back(row.to_vec()),
                )
            };
            self.rows = rows;
            self.state = State::Ran(r);
        }
        if let Some(row) = self.rows.pop_front() {
            self.row = row;
            return Ok(true);
        }
        self.row.clear();
        match std::mem::replace(&mut self.state, State::Ready) {
            State::Ran(Ok(s)) | State::Done(s) => {
                self.state = State::Done(s);
                Ok(false)
            }
            State::Ran(Err(e)) => {
                self.state = State::Done(Stats::default());
                Err(Error::Vm(e))
            }
            State::Ready => unreachable!("the run above set the state"),
        }
    }

    /// Column `i` (from 0) of the current row; NULL past its end.
    pub fn column(&self, i: usize) -> &Value {
        self.row.get(i).unwrap_or(&Value::Null)
    }

    pub fn row(&self) -> &[Value] {
        &self.row
    }

    /// The counts of the finished run: rows, changes, steps.
    pub fn stats(&self) -> Option<Stats> {
        match self.state {
            State::Done(s) => Some(s),
            _ => None,
        }
    }

    /// Ready to run again, with the same arguments (`sqlite3_reset`).
    pub fn reset(&mut self) {
        self.rows.clear();
        self.row.clear();
        self.state = State::Ready;
    }

    /// Done with the statement (`sqlite3_finalize`); dropping it does the
    /// same, so Rust cannot leak one.
    pub fn finalize(self) {}
}
