//! platodb as a library (chapter 12). Two objects, as in SQLite's C API:
//! a `Database`, one open file, and a `Statement`, one prepared program.
//! Eight operations do almost everything: `open`, `prepare`, `bind`,
//! `step`, `column`, `finalize`, `close`, and `exec`, which is the other
//! six in one call.
//!
//! `prepare` takes a `Source`: a request of the key-value front end
//! (`kv`), SQL text (chapter 13), platodb assembly, or the name of a
//! stored program. Whatever it is, it becomes a program, and the program
//! is verified before the statement exists; `step` runs it. A program
//! has no other way in.
//!
//! Chapter 13: `step` runs the program only up to its next row, as
//! SQLite's `sqlite3_step` does, and the run waits in the statement
//! until the next call. While it waits it holds its transaction open, so
//! the database runs nothing else until the statement reaches its end,
//! is reset, or is dropped (25001).
#![forbid(unsafe_code)]

pub mod kv;
pub mod script;

pub use kv::{Batch, Kv, KvOp, Scan, Schema, Start};
pub use platodb_format::Value;
pub use platodb_sql::SqlError;
pub use platodb_store::catalog::Keyspace;
pub use platodb_store::{Options, SyncMode};
pub use platodb_vm::program::{Program, ResultCol, Type};
pub use platodb_vm::{Fixed, Host, Stats};

use platodb_sql::{Compiled, Lookup, NewTable};
use platodb_store::{OsVfs, Pager, StoreError, Vfs, catalog};
use platodb_vm::{Rejected, Run, VerifiedProgram, VmError, stored};
use std::cell::RefCell;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::rc::{Rc, Weak};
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
    /// A SQL statement that does not compile: a syntax error, a name
    /// the catalog does not have, a type mismatch (chapter 13).
    Sql(SqlError),
    /// A request or a program that does not compile.
    Usage(String),
}

impl Error {
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Error::Store(e) => e.sqlstate(),
            Error::Vm(e) => e.code,
            Error::Rejected(r) => Some(r.code),
            Error::Sql(e) => Some(e.code),
            Error::Usage(_) => None,
        }
    }

    /// For a SQL error, psql's two lines: the statement's line and a
    /// caret under the place the error is about.
    pub fn caret(&self, sql: &str) -> Option<String> {
        match self {
            Error::Sql(e) => e.caret(sql),
            _ => None,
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
            Error::Sql(e) => write!(f, "{e}"),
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
    /// One SQL statement (chapter 13).
    Sql(String),
    /// A program in platodb assembly.
    Asm(String),
    /// A program stored in the database file (chapter 11).
    Stored(String),
}

impl Source {
    pub fn stored(name: &str) -> Source {
        Source::Stored(name.into())
    }

    pub fn sql(text: &str) -> Source {
        Source::Sql(text.into())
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
    /// The statement in the middle of its run, holding a transaction:
    /// a weak handle on its token, dead once the statement is dropped.
    busy: RefCell<Option<Weak<()>>>,
}

/// The error for anything the database is asked while a statement waits
/// between two rows with its transaction open.
fn busy() -> Error {
    Error::Store(StoreError::Catalog {
        code: "25001",
        msg: "another statement is in the middle of its run: step it to \
              its end or reset it"
            .into(),
    })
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
            busy: RefCell::new(None),
        })
    }

    /// Closes the file: a checkpoint if this connection wrote (chapter 6).
    pub fn close(self) -> Result<()> {
        self.idle()?;
        Ok(self.pager.into_inner().close()?)
    }

    /// Ok when no statement is in the middle of its run. A statement
    /// dropped in the middle (Rust has no `finalize` to forget) left its
    /// transaction open: it is rolled back here, the first time the
    /// database is used again.
    fn idle(&self) -> Result<()> {
        let mut b = self.busy.borrow_mut();
        match b.as_ref().map(Weak::strong_count) {
            None => Ok(()),
            Some(0) => {
                *b = None;
                let mut p = self.pager.borrow_mut();
                if p.txn() != platodb_store::Txn::None {
                    p.rollback()?;
                }
                Ok(())
            }
            Some(_) => Err(busy()),
        }
    }

    /// Runs `f` in a transaction of its own: committed if it succeeds,
    /// rolled back if not.
    fn txn<T>(
        &self,
        write: bool,
        f: impl FnOnce(&Pager) -> std::result::Result<T, StoreError>,
    ) -> Result<T> {
        self.idle()?;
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

    /// Makes a SQL table: a keyspace whose catalog entry keeps the
    /// table's definition (spec 5.2). `CREATE TABLE` runs this.
    pub fn create_table(&self, t: &NewTable) -> Result<Keyspace> {
        self.txn(true, |p| {
            catalog::create_table(
                p,
                &t.name,
                &t.key_types,
                &t.value_types,
                &t.definition,
            )
        })
    }

    /// What the catalog says about a name, for the SQL binder.
    fn lookup(&self, name: &str) -> std::result::Result<Lookup, SqlError> {
        let found = self.txn(false, |p| catalog::lookup(p, name));
        match found {
            Ok(None) => Ok(Lookup::Missing),
            Ok(Some(ks)) => Ok(match ks.table {
                Some(def) => Lookup::Table(def),
                None => Lookup::Keyspace,
            }),
            Err(e) => Err(SqlError {
                code: e.code().unwrap_or("XX000"),
                msg: e.to_string(),
                pos: None,
            }),
        }
    }

    /// A SQL statement compiled: a program, a table to make, or an
    /// EXPLAIN of either.
    pub fn compile_sql(&self, sql: &str) -> Result<Compiled> {
        platodb_sql::compile(sql, &mut |name| self.lookup(name))
            .map_err(Error::Sql)
    }

    /// The program a source compiles to, not yet verified.
    pub fn compile(&self, src: &Source) -> Result<Program> {
        self.idle()?;
        match src {
            Source::Sql(text) => match self.compile_sql(text)? {
                Compiled::Program(p) => Ok(p),
                _ => Err(Error::Usage(
                    "this statement is not a program (CREATE TABLE, EXPLAIN)"
                        .into(),
                )),
            },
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
        let body = match src.into() {
            Source::Sql(text) => {
                self.idle()?;
                Body::of(self.compile_sql(&text)?)?
            }
            src => Body::Program(verified(self.compile(&src)?)?),
        };
        let n = match &body {
            Body::Program(p) => {
                p.program().regs.iter().filter(|r| r.param).count()
            }
            _ => 0,
        };
        Ok(Statement {
            db: self,
            body,
            args: vec![Value::Null; n],
            row: Vec::new(),
            state: State::Ready,
            token: Rc::new(()),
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
        Ok(match &st.body {
            Body::Program(p) => platodb_vm::disassemble(p.program()),
            Body::Create(t) => create_text(t),
            Body::Lines(l, _) => l.join("\n") + "\n",
        })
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

fn verified(p: Program) -> Result<VerifiedProgram> {
    VerifiedProgram::new(p).map_err(Error::Rejected)
}

/// What `EXPLAIN CREATE TABLE` prints: no program, a host operation.
fn create_text(t: &NewTable) -> String {
    let list = |s: &str| s.replace(' ', ", ");
    format!(
        "; CREATE TABLE is a host operation, not a program:\n\
         ; create keyspace {} ({}) -> ({})\n; definition: {}\n",
        t.name,
        list(&t.key_types),
        list(&t.value_types),
        t.definition
    )
}

/// What a statement does when it steps.
enum Body {
    /// A verified program: SELECT, INSERT, and every other source.
    Program(VerifiedProgram),
    /// CREATE TABLE: a host operation, done at the first step.
    Create(NewTable),
    /// EXPLAIN: the program's assembly, one line per row, and the
    /// program it explains (kept, though not run).
    Lines(Vec<String>, Option<Box<VerifiedProgram>>),
}

impl Body {
    fn of(c: Compiled) -> Result<Body> {
        Ok(match c {
            Compiled::Program(p) => Body::Program(verified(p)?),
            Compiled::CreateTable(t) => Body::Create(t),
            // The program EXPLAIN prints is verified, as it would be to
            // run: what you read is what would run.
            Compiled::Explain(inner) => match Body::of(*inner)? {
                Body::Program(p) => {
                    let text = platodb_vm::disassemble(p.program());
                    let lines = text.lines().map(str::to_string).collect();
                    Body::Lines(lines, Some(Box::new(p)))
                }
                Body::Create(t) => {
                    let lines =
                        create_text(&t).lines().map(str::to_string).collect();
                    Body::Lines(lines, None)
                }
                lines => lines,
            },
        })
    }
}

enum State {
    /// Bound (or not yet), not yet run.
    Ready,
    /// In the middle of its run, which waits here between rows.
    Running(Run),
    /// EXPLAIN handing out its lines: the next one.
    Lines(usize),
    Done(Stats),
}

/// One prepared program: SQLite's `sqlite3_stmt`. It borrows its
/// database, so it cannot outlive it; dropping it is `finalize`.
pub struct Statement<'db> {
    db: &'db Database,
    body: Body,
    args: Vec<Value>,
    row: Vec<Value>,
    state: State,
    /// Alive as long as the statement: the database's busy mark holds a
    /// weak handle on it (a `Drop` here would make every statement
    /// outlive its database's `close` in the borrow checker's eyes).
    token: Rc<()>,
}

const EXPLAIN_COLUMNS: &[ResultCol] = &[];

impl Statement<'_> {
    /// The program it runs (for EXPLAIN, the program it explains). A
    /// CREATE TABLE has none.
    pub fn program(&self) -> &Program {
        match &self.body {
            Body::Program(p) => p.program(),
            Body::Lines(_, Some(p)) => p.program(),
            _ => panic!("a CREATE TABLE statement has no program"),
        }
    }

    /// The result columns: name and type of each (spec 6.6), what
    /// SQLite's `sqlite3_column_name` and `sqlite3_column_decltype` say.
    /// A program that declares none (an INSERT, a kv request) has none.
    pub fn columns(&self) -> &[ResultCol] {
        match &self.body {
            Body::Program(p) => &p.program().results,
            _ => EXPLAIN_COLUMNS,
        }
    }

    /// True for EXPLAIN, whose rows are lines of assembly.
    pub fn is_explain(&self) -> bool {
        matches!(self.body, Body::Lines(..))
    }

    /// The table a CREATE TABLE statement makes.
    pub fn creates(&self) -> Option<&NewTable> {
        match &self.body {
            Body::Create(t) => Some(t),
            _ => None,
        }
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
    /// program has ended. Each call runs the program from where it
    /// stopped to its next `emit`, and no further (chapter 13), so the
    /// first row of a long scan comes back after a few instructions. A
    /// failed run has handed out the rows it emitted before the error;
    /// the error comes from the step that hit it (spec 2.7).
    pub fn step(&mut self) -> Result<bool> {
        self.row.clear();
        if let State::Ready = self.state {
            self.state = match &self.body {
                Body::Lines(..) => State::Lines(0),
                Body::Create(t) => {
                    self.db.create_table(t)?;
                    State::Done(Stats::default())
                }
                Body::Program(p) => {
                    self.db.idle()?;
                    let mut host = self.db.host.borrow_mut();
                    let r = Run::new(&p.verified(), &self.args, &mut **host);
                    match r {
                        Ok(r) => State::Running(r),
                        Err(e) => {
                            self.state = State::Done(Stats::default());
                            return Err(Error::Vm(e));
                        }
                    }
                }
            };
        }
        match &mut self.state {
            State::Running(run) => {
                let Body::Program(p) = &self.body else {
                    unreachable!("only a program runs");
                };
                *self.db.busy.borrow_mut() = Some(Rc::downgrade(&self.token));
                let r = {
                    let mut pager = self.db.pager.borrow_mut();
                    let mut host = self.db.host.borrow_mut();
                    run.resume(p.program(), &mut pager, &mut **host, false)
                };
                match r {
                    Ok(Some(row)) => {
                        self.row = row;
                        Ok(true)
                    }
                    Ok(None) => {
                        *self.db.busy.borrow_mut() = None;
                        self.state = State::Done(run.stats());
                        Ok(false)
                    }
                    Err(e) => {
                        *self.db.busy.borrow_mut() = None;
                        self.state = State::Done(run.stats());
                        Err(Error::Vm(e))
                    }
                }
            }
            State::Lines(i) => {
                let Body::Lines(lines, _) = &self.body else {
                    unreachable!("only EXPLAIN has lines");
                };
                match lines.get(*i) {
                    Some(l) => {
                        self.row = vec![Value::Text(l.clone())];
                        *i += 1;
                        Ok(true)
                    }
                    None => {
                        self.state = State::Done(Stats::default());
                        Ok(false)
                    }
                }
            }
            _ => Ok(false),
        }
    }

    /// Column `i` (from 0) of the current row; NULL past its end.
    pub fn column(&self, i: usize) -> &Value {
        self.row.get(i).unwrap_or(&Value::Null)
    }

    pub fn row(&self) -> &[Value] {
        &self.row
    }

    /// The counts of the run: rows, changes, steps; so far while it is
    /// in the middle, final once it has ended.
    pub fn stats(&self) -> Option<Stats> {
        match &self.state {
            State::Done(s) => Some(*s),
            State::Running(r) => Some(r.stats()),
            _ => None,
        }
    }

    /// Ready to run again, with the same arguments (`sqlite3_reset`). A
    /// run in the middle is abandoned: its transaction rolls back.
    pub fn reset(&mut self) {
        self.abandon();
        self.row.clear();
        self.state = State::Ready;
    }

    fn abandon(&mut self) {
        if let State::Running(r) = &mut self.state {
            // A rollback that fails leaves the pager unusable (chapter 8),
            // and every later call reports that; nothing to add here.
            let _ = r.abandon(&mut self.db.pager.borrow_mut());
            *self.db.busy.borrow_mut() = None;
            self.state = State::Done(r.stats());
        }
    }

    /// Done with the statement (`sqlite3_finalize`); dropping it does the
    /// same, so Rust cannot leak one. A run in the middle rolls back.
    pub fn finalize(mut self) {
        self.abandon();
    }
}
