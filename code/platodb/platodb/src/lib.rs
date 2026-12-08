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
//!
//! Chapter 14: CREATE INDEX and DROP are host operations, like CREATE
//! TABLE; a statement prepared before one of them compiles again before
//! it next runs (the schema version); sorters spill to scratch files
//! beside the database; and `platodb check` can compare every index with
//! its table.
//!
//! Chapter 15: ANALYZE is a host operation that reads every row of a
//! table and keeps its statistics in the table `platodb_stat`; the
//! planner reads them when it compiles a statement. EXPLAIN QUERY PLAN
//! prints the plan with its estimates, and EXPLAIN ANALYZE runs the
//! program, counting how often each instruction ran, and prints the
//! estimates beside the real counts.
//!
//! Chapter 17: CREATE PROPERTY GRAPH and DROP PROPERTY GRAPH are host
//! operations too. A graph's definition is a row of the table
//! `platodb_graph`, made with the first graph; the indexes its edge
//! tables need are made and filled in the same transaction.
//!
//! Chapter 18: `prepare_transaction` takes several requests, from any
//! front ends (SQL statements, key-value requests, assembly, stored
//! programs), and links their programs into one (`platodb_vm::link`):
//! one verified program, one transaction, so a row, an edge, a document
//! and a session are written together or not at all.
//!
//! Chapter 19: a table may keep its rows a second time, column by
//! column, in a column copy that every write keeps in step, in the same
//! transaction. `ALTER TABLE ... SET (layout = ...)` asks for one or for
//! none; a table left to `auto` gets one when this connection keeps
//! scanning it whole, and loses it when it is mostly written (the
//! layout policy, `observe`).
//!
//! Chapter 21: with the feature `capi`, the module `capi` is the C ABI,
//! the only code in this crate allowed `unsafe` (every other module is
//! denied it); `files` exports and imports a database as one file.
//!
//! Chapter 22: a transaction block, BEGIN ... COMMIT over several
//! statements, as a server's session needs (`Block`); TRUNCATE and
//! ALTER TABLE ... ADD PRIMARY KEY, which pgbench runs; and a check, at
//! the start of each run, that the catalog is the one the statement was
//! compiled against, so that another connection's CREATE INDEX or DROP
//! makes it compile again instead of running stale.
#![deny(unsafe_code)]

#[cfg(feature = "capi")]
#[allow(unsafe_code)]
pub mod capi;
pub mod files;
pub mod kv;
pub mod script;

pub use kv::{Batch, Kv, KvOp, Scan, Schema, Start};
pub use platodb_format::Value;
pub use platodb_sql::SqlError;
pub use platodb_store::catalog::Keyspace;
pub use platodb_store::{Options, SyncMode};
pub use platodb_vm::program::{Program, ResultCol, Type};
pub use platodb_vm::{Fixed, Host, Stats};

use platodb_sql::AddKey;
use platodb_sql::ast::TxnStmt;
use platodb_sql::graph::{GRAPH_DEF, GRAPH_TABLE, NewGraph};
use platodb_sql::plan::Options as PlanOptions;
use platodb_sql::table::Layout;
use platodb_sql::{
    Compiled, Index, Lookup, NewIndex, NewTable, PlanLine, SetLayout, Table,
    Use,
};
use platodb_store::{
    BTree, Cursor, OsVfs, Pager, StoreError, Txn, Vfs, VfsFile, catalog,
    columns,
};
use platodb_vm::{Rejected, Run, VerifiedProgram, VmError, stored};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::Path;
use std::path::PathBuf;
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
    /// Chapter 14: one more each time this connection changes the
    /// schema; a statement prepared under an older one compiles again.
    schema: Cell<u64>,
    /// Where sorters spill: beside the database file, if it is on the
    /// operating system's file system; else the host's scratch (memory).
    scratch: Option<(PathBuf, Cell<u64>)>,
    /// Sort memory chosen by the user, over the host's (13.2.4).
    sort_memory: Cell<Option<u64>>,
    /// Run each intrinsic's reference program instead (spec 9.1): for
    /// tests and for counting what an intrinsic saves.
    reference: Cell<bool>,
    /// Chapter 15: the join methods the planner may use (hash, nested
    /// loop with a scan, nested loop with a seek).
    methods: Cell<(bool, bool, bool)>,
    /// Chapter 19: whether the planner may scan column copies; whether
    /// the layout policy runs; whether a new `auto` table gets a copy
    /// at once (for tests that run everything both ways).
    columns: Cell<bool>,
    /// Chapter 23: group tables and top-N sorters allowed.
    sort_methods: Cell<(bool, bool)>,
    always_groups: Cell<bool>,
    policy: Cell<bool>,
    default_columnar: Cell<bool>,
    /// The policy's counts per table since its layout last changed:
    /// statements that scanned it whole, and that wrote it.
    usage: RefCell<BTreeMap<String, (u64, u64)>>,
    /// What the policy did, for the shell to print.
    notices: RefCell<Vec<String>>,
    /// The page fetches the policy's builds and drops took, so that a
    /// statement's count can leave them out.
    policy_fetches: Cell<u64>,
    /// Chapter 22: whether a transaction block is open, or failed.
    block: Cell<Block>,
    /// The page fetches the catalog checks took (`catalog_digest`), left
    /// out of `page_fetches`: they are the server's, not the query's.
    check_fetches: Cell<u64>,
}

/// Chapter 22: a connection's transaction block (spec 12.1). `BEGIN`
/// opens one: from then on each statement's commit is held, so every
/// statement reads the snapshot the first one took and the writes of all
/// of them commit together at `COMMIT`. A statement that fails rolls the
/// whole block back and leaves it `Failed`, as PostgreSQL does: every
/// statement but `COMMIT` and `ROLLBACK` then fails with 25P02.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    None,
    Open,
    Failed,
}

/// Chapter 22: 25P02, a statement in a failed transaction block.
fn aborted() -> Error {
    Error::Store(StoreError::Catalog {
        code: "25P02",
        msg: "current transaction is aborted, commands ignored until end \
              of transaction block"
            .into(),
    })
}

/// Chapter 19: the layout policy's thresholds. A table left to `auto`
/// gets a column copy after this many statements scanned it whole by
/// its rows, if they outnumber the statements that wrote it since and
/// the planner expects at least `POLICY_MIN_ROWS` rows (two groups);
/// it loses the copy after `POLICY_WRITES` writes, if writes outnumber
/// scans `POLICY_RATIO` to one.
pub const POLICY_SCANS: u64 = 3;
pub const POLICY_MIN_ROWS: f64 = 2048.0;
pub const POLICY_WRITES: u64 = 8;
pub const POLICY_RATIO: u64 = 4;

/// Chapter 19: makes table `table`'s column copy and fills it from its
/// rows, in the caller's write transaction.
fn build_copy(
    p: &Pager,
    table: &str,
) -> std::result::Result<columns::Built, StoreError> {
    let ks = catalog::require(p, table)?;
    let name = columns::copy_name(table);
    let def = format!("{}{table}", columns::MARK);
    let c = catalog::create_table(p, &name, "int bytes", "bytes", &def)?;
    columns::build(&BTree::open(p, ks.root), &BTree::open(p, c.root))
}

fn built_text(b: &columns::Built) -> String {
    format!(
        "{} {} in {} {}",
        b.rows,
        if b.rows == 1 { "row" } else { "rows" },
        b.groups,
        if b.groups == 1 { "group" } else { "groups" }
    )
}

/// A scratch file in the database's folder, removed when dropped.
struct ScratchFile {
    file: Option<Box<dyn VfsFile>>,
    path: PathBuf,
}

impl VfsFile for ScratchFile {
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        self.file.as_ref().expect("open").read_at(buf, off)
    }
    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        self.file.as_ref().expect("open").write_at(buf, off)
    }
    fn size(&self) -> io::Result<u64> {
        self.file.as_ref().expect("open").size()
    }
    fn set_size(&self, len: u64) -> io::Result<()> {
        self.file.as_ref().expect("open").set_size(len)
    }
    fn sync(&self, _: SyncMode) -> io::Result<()> {
        // Scratch lives no longer than the run: nothing to make durable.
        Ok(())
    }
}

impl Drop for ScratchFile {
    fn drop(&mut self) {
        // Closed first: Windows does not remove an open file.
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The host a run sees: the database's own, with the database's choices
/// of sort memory and scratch files on top.
struct RunHost<'a> {
    inner: &'a mut dyn Host,
    db: &'a Database,
}

impl Host for RunHost<'_> {
    fn now(&mut self) -> i64 {
        self.inner.now()
    }
    fn seed(&mut self) -> u64 {
        self.inner.seed()
    }
    fn fuel(&mut self) -> u64 {
        self.inner.fuel()
    }
    fn sort_memory(&mut self) -> u64 {
        match self.db.sort_memory.get() {
            Some(m) => m,
            None => self.inner.sort_memory(),
        }
    }
    fn scratch(&mut self) -> io::Result<Box<dyn VfsFile>> {
        let Some((base, n)) = &self.db.scratch else {
            return self.inner.scratch();
        };
        // A name no other file has: the database's, `-sort`, a number.
        loop {
            let i = n.get();
            n.set(i + 1);
            let mut name = base.clone().into_os_string();
            name.push(format!("-sort{i}"));
            let path = PathBuf::from(name);
            match OsVfs.open(&path, true) {
                Ok(f) => {
                    return Ok(Box::new(ScratchFile {
                        file: Some(f),
                        path,
                    }));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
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
        let mut db = Database::open_with(
            &OsVfs,
            path.as_ref(),
            Options::default(),
            Box::new(SystemHost),
        )?;
        db.scratch = Some((path.as_ref().to_path_buf(), Cell::new(0)));
        Ok(db)
    }

    /// Opens with a host of the caller's, on the operating system's file
    /// system, with sorters spilling beside the file.
    pub fn open_os(
        path: impl AsRef<Path>,
        opts: Options,
        host: Box<dyn Host>,
    ) -> Result<Database> {
        let mut db = Database::open_with(&OsVfs, path.as_ref(), opts, host)?;
        db.scratch = Some((path.as_ref().to_path_buf(), Cell::new(0)));
        Ok(db)
    }

    /// The most bytes a sorter keeps in memory before it spills (spec
    /// 13.2.4); None for the host's choice (4 MiB by default).
    pub fn set_sort_memory(&self, bytes: Option<u64>) {
        self.sort_memory.set(bytes);
    }

    /// Pages fetched from the buffer pool since the database opened:
    /// the hits and the misses, so a count of the pages a statement
    /// looked at, whether or not they were in memory (chapter 14).
    pub fn page_fetches(&self) -> u64 {
        let s = self.pager.borrow().stats();
        s.hits + s.misses - self.check_fetches.get()
    }

    /// Chapter 19: of those, the ones the layout policy took to build
    /// and drop column copies before statements ran.
    pub fn policy_page_fetches(&self) -> u64 {
        self.policy_fetches.get()
    }

    /// Chapter 15: which join methods the planner may choose, for the
    /// statements prepared from now on: hash joins, nested loops that
    /// scan the inner table, nested loops that seek into it. One that is
    /// off is still used when nothing else can do the join, as with
    /// PostgreSQL's `enable_hashjoin` and its siblings.
    pub fn set_join_methods(&self, hash: bool, nested: bool, index: bool) {
        self.methods.set((hash, nested, index));
        self.schema.set(self.schema.get() + 1);
    }

    /// The planner's options: query memory as the runs will have it.
    fn plan_options(&self) -> PlanOptions {
        let memory = match self.sort_memory.get() {
            Some(m) => m,
            None => self.host.borrow_mut().sort_memory(),
        };
        let (hash, nested, index) = self.methods.get();
        PlanOptions {
            memory,
            hash,
            nested,
            index,
            columns: self.columns.get(),
            hash_agg: self.sort_methods.get().0,
            always_hash_agg: self.always_groups.get(),
            top_n: self.sort_methods.get().1,
        }
    }

    /// Chapter 23: whether GROUP BY may use a group table (hash
    /// aggregation) and ORDER BY with a LIMIT a top-N sorter, for the
    /// statements prepared from now on. Off, both sort every row, as
    /// before chapter 23: for runs that compare the two.
    pub fn set_sort_methods(&self, hash_agg: bool, top_n: bool) {
        self.sort_methods.set((hash_agg, top_n));
        self.schema.set(self.schema.get() + 1);
    }

    /// Chapter 23, for tests: a group table for every GROUP BY, even
    /// when the planner expects more groups than query memory holds.
    pub fn set_always_group_tables(&self, on: bool) {
        self.always_groups.set(on);
        self.schema.set(self.schema.get() + 1);
    }

    /// Chapter 19: whether the planner may scan column copies, for the
    /// statements prepared from now on. Off, every query reads rows:
    /// for tests that run each query both ways.
    pub fn set_column_scans(&self, on: bool) {
        self.columns.set(on);
        self.schema.set(self.schema.get() + 1);
    }

    /// Chapter 19: whether this connection's layout policy builds and
    /// drops column copies of `auto` tables (on by default).
    pub fn set_layout_policy(&self, on: bool) {
        self.policy.set(on);
    }

    /// Chapter 19: a table made from now on with layout `auto` gets its
    /// column copy at once, as `columnar` would.
    pub fn set_default_columnar(&self, on: bool) {
        self.default_columnar.set(on);
    }

    /// Chapter 19: what the layout policy did since the last call.
    pub fn take_notices(&self) -> Vec<String> {
        self.notices.take()
    }

    /// Chapter 19: ALTER TABLE ... SET (layout = ...): the definition
    /// kept, and the column copy built or dropped, in one transaction.
    pub fn set_layout(&self, sl: &SetLayout) -> Result<String> {
        let msg = self.txn(true, |p| {
            catalog::set_definition(p, &sl.table, &sl.definition)?;
            let what = match (sl.layout, &sl.copy) {
                (Layout::Columnar, None) => {
                    let b = build_copy(p, &sl.table)?;
                    format!(
                        ", built its column copy {} ({})",
                        columns::copy_name(&sl.table),
                        built_text(&b)
                    )
                }
                (Layout::Rows, Some(c)) => {
                    catalog::drop(p, c)?;
                    format!(", dropped its column copy {c}")
                }
                _ => String::new(),
            };
            Ok(format!(
                "table {}: layout {}{what}",
                sl.table,
                sl.layout.name()
            ))
        })?;
        self.usage.borrow_mut().remove(&sl.table);
        self.schema.set(self.schema.get() + 1);
        Ok(msg)
    }

    /// Chapter 19: the layout policy. Each statement that runs reports
    /// how it uses each table (`platodb_sql::Use`); the counts decide.
    /// Like a JIT compiler that compiles a method after it has run often
    /// enough and throws the code away when its assumptions stop
    /// holding, the policy builds a column copy for a table that keeps
    /// being scanned whole, and drops it when writes take over. True if
    /// it changed a layout (the statement compiles again).
    fn observe(&self, uses: &[(String, Use)]) -> bool {
        // Chapter 22: and not inside a transaction block, whose snapshot
        // and writes are the user's.
        if !self.policy.get()
            || self.idle().is_err()
            || self.block.get() != Block::None
        {
            return false;
        }
        let mut changed = false;
        let before = self.page_fetches();
        for (table, u) in uses {
            let (scans, writes) = {
                let mut m = self.usage.borrow_mut();
                let e = m.entry(table.clone()).or_insert((0, 0));
                match u {
                    Use::Scan { .. } => e.0 += 1,
                    Use::Write => e.1 += 1,
                }
                *e
            };
            let (layout, copy) = match self.lookup(table) {
                Ok(Lookup::Table(def, ixs, _)) => (
                    Table::parse(&def).map(|t| t.layout).ok(),
                    ixs.iter().any(|d| columns::copy_of(d).is_some()),
                ),
                _ => (None, false),
            };
            if layout != Some(Layout::Auto) {
                continue;
            }
            let notice = match u {
                Use::Scan { rows, .. }
                    if !copy
                        && *rows >= POLICY_MIN_ROWS
                        && scans >= POLICY_SCANS
                        && scans > writes =>
                {
                    self.txn(true, |p| build_copy(p, table)).ok().map(|b| {
                        format!(
                            "platodb: {table} was scanned whole {scans} times \
                             ({}): built its column copy {} ({})",
                            plural(writes, "write"),
                            columns::copy_name(table),
                            built_text(&b)
                        )
                    })
                }
                Use::Write
                    if copy
                        && writes >= POLICY_WRITES
                        && writes > POLICY_RATIO * scans =>
                {
                    let c = columns::copy_name(table);
                    self.txn(true, |p| catalog::drop(p, &c)).ok().map(|_| {
                        format!(
                            "platodb: {table} was written {writes} times \
                             ({}): dropped its column copy {c}",
                            plural(scans, "scan")
                        )
                    })
                }
                _ => None,
            };
            if let Some(n) = notice {
                self.usage.borrow_mut().remove(table);
                self.notices.borrow_mut().push(n);
                changed = true;
            }
        }
        if changed {
            self.schema.set(self.schema.get() + 1);
        }
        let spent = self.page_fetches() - before;
        self.policy_fetches.set(self.policy_fetches.get() + spent);
        changed
    }

    /// Runs every intrinsic as its reference program (spec 9.1) in the
    /// statements prepared from now on.
    pub fn set_reference_intrinsics(&self, on: bool) {
        self.reference.set(on);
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
            schema: Cell::new(0),
            scratch: None,
            sort_memory: Cell::new(None),
            reference: Cell::new(false),
            methods: Cell::new((true, true, true)),
            columns: Cell::new(true),
            sort_methods: Cell::new((true, true)),
            always_groups: Cell::new(false),
            policy: Cell::new(true),
            default_columnar: Cell::new(false),
            usage: RefCell::new(BTreeMap::new()),
            notices: RefCell::new(Vec::new()),
            policy_fetches: Cell::new(0),
            block: Cell::new(Block::None),
            check_fetches: Cell::new(0),
        })
    }

    /// Chapter 22: what this connection's WAL did: frames, commits,
    /// syncs (a server prints them as a session ends).
    pub fn wal_stats(&self) -> platodb_store::WalStats {
        self.pager.borrow().wal_stats()
    }

    /// Chapter 22: whether a transaction block is open (or failed).
    pub fn block(&self) -> Block {
        self.block.get()
    }

    /// Chapter 22: BEGIN, COMMIT or ROLLBACK (spec 12.1). Returns the
    /// command PostgreSQL reports for it: COMMIT of a failed block is a
    /// ROLLBACK. BEGIN in a block and COMMIT or ROLLBACK outside one
    /// change nothing and leave PostgreSQL's warning in the notices.
    pub fn transaction(&self, t: TxnStmt) -> Result<&'static str> {
        self.idle()?;
        let warn = |w: &str| {
            self.notices.borrow_mut().push(format!("WARNING: {w}"));
        };
        let mut p = self.pager.borrow_mut();
        Ok(match (t, self.block.get()) {
            (TxnStmt::Begin, Block::None) => {
                p.hold(true);
                self.block.set(Block::Open);
                "BEGIN"
            }
            (TxnStmt::Begin, Block::Open) => {
                warn("there is already a transaction in progress");
                "BEGIN"
            }
            (TxnStmt::Begin, Block::Failed) => return Err(aborted()),
            (TxnStmt::Commit, Block::Open) => {
                self.block.set(Block::None);
                p.release()?;
                "COMMIT"
            }
            (TxnStmt::Commit | TxnStmt::Rollback, Block::None) => {
                warn("there is no transaction in progress");
                if t == TxnStmt::Commit {
                    "COMMIT"
                } else {
                    "ROLLBACK"
                }
            }
            (_, _) => {
                self.block.set(Block::None);
                p.hold(false);
                p.rollback()?;
                "ROLLBACK"
            }
        })
    }

    /// Chapter 22: an error inside an open block ends it: what the block
    /// wrote is rolled back now, and it waits for COMMIT or ROLLBACK.
    fn guard<T>(&self, r: Result<T>) -> Result<T> {
        if r.is_err() && self.block.get() == Block::Open {
            self.block.set(Block::Failed);
            if let Ok(mut p) = self.pager.try_borrow_mut()
                && p.txn() != Txn::None
            {
                p.rollback()?;
            }
        }
        r
    }

    /// Chapter 22: a fingerprint of the catalog in the open transaction's
    /// snapshot: every keyspace's name, schema and definition (not its
    /// root, which a program looks up when it begins). A statement
    /// compiled under another catalog compiles again before it runs:
    /// another connection may have made an index its writes must keep.
    fn catalog_digest(&self) -> Result<u32> {
        let before = self.pager.borrow().stats();
        let list = self.txn(false, catalog::list)?;
        let mut crc = 0;
        for ks in list {
            let (k, v) = ks.schema.unwrap_or_default();
            let t = ks.table.unwrap_or_default();
            for part in [&ks.name, &k, &v, &t] {
                crc = platodb_format::crc32c::append(crc, part.as_bytes());
                crc = platodb_format::crc32c::append(crc, &[0]);
            }
        }
        let after = self.pager.borrow().stats();
        let spent = (after.hits + after.misses) - (before.hits + before.misses);
        self.check_fetches.set(self.check_fetches.get() + spent);
        Ok(crc)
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
                // Chapter 22: inside a block the transaction is the
                // block's; the dropped statement only read in it.
                if p.txn() != platodb_store::Txn::None
                    && self.block.get() == Block::None
                {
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
        // Chapter 22: inside a transaction already open (a block's, or
        // the one a statement opened to check the catalog), `f` runs in
        // it, and its owner ends it.
        if p.txn() != Txn::None {
            if write {
                p.begin_write()?;
            }
            return f(&p).map_err(Error::from);
        }
        // A read for the compiler is no statement of the block: it must
        // not take the block's snapshot, so its commit is not held. A
        // write (DDL in a block) is the block's.
        let held = p.held();
        if held && !write {
            p.hold(false);
        }
        if write {
            p.begin_write()?;
        } else {
            p.begin()?;
        }
        let r = match f(&p) {
            Ok(v) => p.commit().map(|_| v).map_err(Error::from),
            Err(e) => {
                p.rollback()?;
                Err(e.into())
            }
        };
        p.hold(held);
        r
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
        // Chapter 19: `columnar` makes its (empty) column copy with it.
        let layout = Table::parse(&t.definition).map(|t| t.layout);
        let copy = match layout {
            Ok(Layout::Columnar) => true,
            Ok(Layout::Auto) => self.default_columnar.get(),
            _ => false,
        };
        let ks = self.txn(true, |p| {
            let ks = catalog::create_table(
                p,
                &t.name,
                &t.key_types,
                &t.value_types,
                &t.definition,
            )?;
            if copy {
                build_copy(p, &t.name)?;
            }
            Ok(ks)
        })?;
        self.schema.set(self.schema.get() + 1);
        Ok(ks)
    }

    /// Makes an index (chapter 14) and fills it from the table's rows,
    /// in one transaction: a crash leaves no index or a whole one. A
    /// UNIQUE index over rows that are not unique is an error (23505),
    /// and nothing stays. Returns the number of entries.
    pub fn create_index(&self, ni: &NewIndex) -> Result<u64> {
        let n = self.txn(true, |p| fill_index(p, ni))?;
        self.schema.set(self.schema.get() + 1);
        Ok(n)
    }

    /// Makes a property graph (chapter 17): its row of `platodb_graph`
    /// (the table made first, if this is the first graph) and the indexes
    /// its edge tables need, filled, all in one transaction. Returns the
    /// entries of each index.
    pub fn create_graph(&self, ng: &NewGraph) -> Result<Vec<u64>> {
        let gt = Table::parse(GRAPH_DEF).map_err(Error::Sql)?;
        let n = self.txn(true, |p| {
            let ks = match catalog::lookup(p, GRAPH_TABLE)? {
                Some(k) => k,
                None => catalog::create_table(
                    p,
                    GRAPH_TABLE,
                    &gt.key_types(),
                    &gt.value_types(),
                    &gt.definition(),
                )?,
            };
            let (k, v) = gt.encode(&platodb_sql::graph::row(ng));
            let tree = BTree::open(p, ks.root);
            if tree.get(&k)?.is_some() {
                return Err(StoreError::Catalog {
                    code: "42P07",
                    msg: format!("relation \"{}\" already exists", ng.name),
                });
            }
            tree.put(&k, &v)?;
            let mut n = Vec::new();
            for ni in &ng.indexes {
                n.push(fill_index(p, ni)?);
            }
            Ok(n)
        })?;
        self.schema.set(self.schema.get() + 1);
        Ok(n)
    }

    /// Drops a property graph: its row of `platodb_graph`. Its tables and
    /// their indexes stay.
    pub fn drop_graph(&self, name: &str) -> Result<()> {
        self.txn(true, |p| {
            let gone = || StoreError::Catalog {
                code: "42P01",
                msg: format!("property graph \"{name}\" does not exist"),
            };
            let ks = catalog::lookup(p, GRAPH_TABLE)?.ok_or_else(gone)?;
            let k = platodb_format::key::encode(&[Value::Text(name.into())]);
            let tree = BTree::open(p, ks.root);
            if !tree.delete(&k)? {
                return Err(gone());
            }
            Ok(())
        })?;
        self.schema.set(self.schema.get() + 1);
        Ok(())
    }

    /// Drops keyspaces in one transaction: a table and its indexes.
    pub fn drop_all(&self, names: &[String]) -> Result<()> {
        self.txn(true, |p| {
            for n in names {
                catalog::drop(p, n)?;
            }
            Ok(())
        })?;
        self.schema.set(self.schema.get() + 1);
        Ok(())
    }

    /// Chapter 22: TRUNCATE: each keyspace (a table, its indexes, its
    /// column copy) emptied in one transaction.
    pub fn truncate(&self, names: &[String]) -> Result<()> {
        self.txn(true, |p| {
            for n in names {
                catalog::empty(p, n)?;
            }
            Ok(())
        })
    }

    /// Chapter 22: ALTER TABLE ... ADD PRIMARY KEY: the table's rows
    /// copied into a new tree keyed by the columns, the catalog entry
    /// pointed at it, the old tree freed, in one transaction. A NULL in
    /// a key column is 23502 and a key twice is 23505, PostgreSQL's
    /// errors for the same statement; then nothing changes.
    pub fn add_key(&self, a: &AddKey) -> Result<String> {
        let old = Table::parse(&a.old).map_err(Error::Sql)?;
        let new = Table::parse(&a.definition).map_err(Error::Sql)?;
        let n = self.txn(true, |p| {
            let ks = catalog::require(p, &a.table)?;
            let src = BTree::open(p, ks.root);
            let dst = BTree::create(p)?;
            let mut c = Cursor::new(&src);
            c.first()?;
            let mut n = 0u64;
            while c.valid() {
                let (k, v) = (c.key().to_vec(), c.value()?);
                let row =
                    old.decode(&k, &v).map_err(|what| StoreError::Corrupt {
                        page: ks.root,
                        what,
                    })?;
                for &col in &new.key {
                    if row[col] == Value::Null {
                        return Err(StoreError::Catalog {
                            code: "23502",
                            msg: format!(
                                "column \"{}\" of relation \"{}\" contains \
                                 null values",
                                new.columns[col].name, a.table
                            ),
                        });
                    }
                }
                let (nk, nv) = new.encode(&row);
                if dst.get(&nk)?.is_some() {
                    return Err(StoreError::Catalog {
                        code: "23505",
                        msg: format!(
                            "could not create unique index \"{}\": key {} \
                             is duplicated",
                            a.pkey,
                            show_key(&nk)
                        ),
                    });
                }
                dst.put(&nk, &nv)?;
                n += 1;
                c.next()?;
            }
            catalog::replace(
                p,
                &a.table,
                dst.root(),
                (&a.key_types, &a.value_types),
                Some(&a.definition),
            )?;
            src.destroy()?;
            // A column copy is keyed by the table's key: built again.
            if let Some(c) = &a.copy {
                catalog::drop(p, c)?;
                build_copy(p, &a.table)?;
            }
            Ok(n)
        })?;
        self.schema.set(self.schema.get() + 1);
        Ok(format!(
            "table {}: primary key ({}), {n} {}",
            a.table,
            a.columns.join(", "),
            if n == 1 { "row" } else { "rows" }
        ))
    }

    /// The tables and their indexes, as the SQL front end reads them.
    fn tables(&self) -> Result<Vec<TableRoots>> {
        let all = self.keyspaces()?;
        let mut out = Vec::new();
        for ks in &all {
            let Some(def) = &ks.table else { continue };
            if Index::table_of(def).is_some() || columns::copy_of(def).is_some()
            {
                continue;
            }
            let Ok(mut t) = Table::parse(def) else {
                continue;
            };
            let mut ixs = Vec::new();
            for x in &all {
                let Some(d) = &x.table else { continue };
                if Index::table_of(d).as_deref() == Some(t.name.as_str())
                    && let Ok(ix) = Index::parse(d, &mut t)
                {
                    ixs.push((ix, x.root));
                }
            }
            out.push((t, ixs, ks.root));
        }
        Ok(out)
    }

    /// Chapter 14: every index against its table. For each index, the
    /// entries its table's rows should have (`Index::entry`) and the
    /// entries it has must be the same set: what the programs of INSERT,
    /// UPDATE and DELETE wrote, checked by code that shares none of
    /// their instructions. One line per index.
    pub fn check_indexes(&self) -> Result<Vec<(String, bool)>> {
        let tables = self.tables()?;
        self.txn(false, |p| {
            let mut lines = Vec::new();
            for (t, ixs, root) in &tables {
                for (ix, iroot) in ixs {
                    let mut want = Vec::new();
                    let table = BTree::open(p, *root);
                    let mut c = Cursor::new(&table);
                    c.first()?;
                    let mut bad = 0u64;
                    while c.valid() {
                        let (k, v) = (c.key().to_vec(), c.value()?);
                        match ix.entry(t, &k, &v) {
                            Ok(e) => want.push(e),
                            Err(_) => bad += 1,
                        }
                        c.next()?;
                    }
                    want.sort();
                    let index = BTree::open(p, *iroot);
                    let mut c = Cursor::new(&index);
                    c.first()?;
                    let mut have = Vec::new();
                    while c.valid() {
                        have.push((c.key().to_vec(), c.value()?));
                        c.next()?;
                    }
                    let missing = want
                        .iter()
                        .filter(|e| have.binary_search(e).is_err())
                        .count();
                    let extra = have
                        .iter()
                        .filter(|e| want.binary_search(e).is_err())
                        .count();
                    let ok = missing == 0 && extra == 0 && bad == 0;
                    let line = if ok {
                        format!(
                            "index {} on {}: ok, {} entries for {} rows",
                            ix.name,
                            t.name,
                            have.len(),
                            want.len()
                        )
                    } else {
                        format!(
                            "index {} on {}: {missing} entries missing, \
                             {extra} extra, {bad} rows unreadable",
                            ix.name, t.name
                        )
                    };
                    lines.push((line, ok));
                }
            }
            // Chapter 19: every column copy against its table, read back
            // from its chunks by code that shares nothing with the
            // instructions that wrote it (`columns::rows` also checks
            // each group's header and zone maps).
            for ks in catalog::list(p)? {
                let Some(t) = ks.table.as_deref().and_then(columns::copy_of)
                else {
                    continue;
                };
                let table = catalog::require(p, t)?;
                let mut want = Vec::new();
                let tree = BTree::open(p, table.root);
                let mut c = Cursor::new(&tree);
                c.first()?;
                while c.valid() {
                    want.push((c.key().to_vec(), c.value()?));
                    c.next()?;
                }
                let copy = BTree::open(p, ks.root);
                let line = match columns::rows(&copy) {
                    Ok(have) if have == want => {
                        let groups = columns::headers(&copy)?.len();
                        let n = |n: usize, w: &str| match n {
                            1 => format!("1 {w}"),
                            n => format!("{n} {w}s"),
                        };
                        Ok(format!(
                            "column copy {} of {t}: ok, {} in {}",
                            ks.name,
                            n(have.len(), "row"),
                            n(groups, "group")
                        ))
                    }
                    Ok(have) => Err(format!(
                        "column copy {} of {t}: {} rows where the table has \
                         {}, or other values",
                        ks.name,
                        have.len(),
                        want.len()
                    )),
                    Err(e) => Err(format!("column copy {}: {e}", ks.name)),
                };
                lines.push(match line {
                    Ok(l) => (l, true),
                    Err(l) => (l, false),
                });
            }
            Ok(lines)
        })
    }

    /// What the catalog says about a name, for the SQL binder.
    fn lookup(&self, name: &str) -> std::result::Result<Lookup, SqlError> {
        let found = self.txn(false, |p| {
            let ks = catalog::lookup(p, name)?;
            // A table's indexes: the catalog entries whose definition is
            // an index on it (chapter 14).
            let mut ixs = Vec::new();
            let mut stat = None;
            if ks.as_ref().is_some_and(|k| k.table.is_some()) {
                for x in catalog::list(p)? {
                    // Chapter 15: the statistics table, found in the
                    // same walk of the catalog (no page more without it).
                    if x.name == platodb_sql::stats::STAT_TABLE {
                        stat = Some(x.root);
                    }
                    // Chapter 19: and its column copy, the same way.
                    if let Some(d) = x.table
                        && (Index::table_of(&d).as_deref() == Some(name)
                            || columns::copy_of(&d) == Some(name))
                    {
                        ixs.push(d);
                    }
                }
            }
            let rows = match stat {
                Some(root) => stat_rows(p, root, name)?,
                None => Vec::new(),
            };
            // Chapter 17: a name no keyspace has may be a graph's.
            let graph = match &ks {
                Some(_) => None,
                None => graph_def(p, name)?,
            };
            Ok((ks, ixs, rows, graph))
        });
        match found {
            Ok((None, _, _, Some(def))) => Ok(Lookup::Graph(def)),
            Ok((None, ..)) => Ok(Lookup::Missing),
            Ok((Some(ks), ixs, rows, _)) => Ok(match ks.table {
                Some(def) if columns::copy_of(&def).is_some() => {
                    let t = columns::copy_of(&def).unwrap_or_default();
                    Lookup::Columns(t.to_string())
                }
                Some(def) => match Index::table_of(&def) {
                    Some(t) => Lookup::Index(t),
                    None => Lookup::Table(def, ixs, rows),
                },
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
        let opts = self.plan_options();
        platodb_sql::compile_with(sql, &mut |name| self.lookup(name), &opts)
            .map_err(Error::Sql)
    }

    /// ANALYZE (chapter 15): every row of each table read, and its
    /// statistics written to `platodb_stat` in place of the old ones,
    /// in one transaction. No names: every table. Returns what it did.
    pub fn analyze(&self, names: &[String]) -> Result<String> {
        use platodb_sql::stats::{STAT_DEF, STAT_TABLE, analyze};
        let stat_t = Table::parse(STAT_DEF).map_err(Error::Sql)?;
        let done = self.txn(true, |p| {
            let all = catalog::list(p)?;
            let mut todo = Vec::new();
            for ks in &all {
                let Some(def) = &ks.table else { continue };
                // Chapter 19: nor a column copy.
                if ks.name == STAT_TABLE
                    || Index::table_of(def).is_some()
                    || columns::copy_of(def).is_some()
                {
                    continue;
                }
                if names.is_empty() || names.contains(&ks.name) {
                    todo.push(ks.clone());
                }
            }
            let stat = match all.iter().find(|k| k.name == STAT_TABLE) {
                Some(k) => k.clone(),
                None => catalog::create_table(
                    p,
                    STAT_TABLE,
                    &stat_t.key_types(),
                    &stat_t.value_types(),
                    &stat_t.definition(),
                )?,
            };
            let st = BTree::open(p, stat.root);
            let mut done = Vec::new();
            for ks in todo {
                let def = ks.table.clone().unwrap_or_default();
                let corrupt = |what: String| StoreError::Corrupt {
                    page: ks.root,
                    what,
                };
                let mut t = Table::parse(&def).map_err(|e| corrupt(e.msg))?;
                // Chapter 16: its path indexes' paths are columns too.
                for ix in all.iter().filter_map(|k| k.table.as_ref()) {
                    if Index::table_of(ix).as_deref() == Some(&t.name) {
                        Index::parse(ix, &mut t).map_err(|e| corrupt(e.msg))?;
                    }
                }
                let tree = BTree::open(p, ks.root);
                let mut c = Cursor::new(&tree);
                c.first()?;
                let mut rows = Vec::new();
                while c.valid() {
                    let (k, v) = (c.key().to_vec(), c.value()?);
                    rows.push(t.decode(&k, &v).map_err(corrupt)?);
                    c.next()?;
                }
                for k in stat_keys(p, stat.root, &t.name)? {
                    st.delete(&k)?;
                }
                for r in analyze(&t, &rows) {
                    let (k, v) = stat_t.encode(&r);
                    st.put(&k, &v)?;
                }
                done.push(format!("{} ({} rows)", t.name, rows.len()));
            }
            Ok(done)
        })?;
        self.schema.set(self.schema.get() + 1);
        Ok(if done.is_empty() {
            "analyzed no table".to_string()
        } else {
            format!("analyzed {}", done.join(", "))
        })
    }

    /// The program a source compiles to, not yet verified.
    pub fn compile(&self, src: &Source) -> Result<Program> {
        self.idle()?;
        match src {
            Source::Sql(text) => match self.compile_sql(text)? {
                Compiled::Program(p) => Ok(self.maybe_expand(p)),
                _ => Err(Error::Usage(
                    "this statement is not a program (CREATE TABLE, EXPLAIN)"
                        .into(),
                )),
            },
            Source::Kv(op) => kv::compile(op, &mut |ks| self.schema(ks))
                .map(|p| self.maybe_expand(p)),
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

    /// The program with its intrinsics as reference programs, if this
    /// database runs those (spec 9.1).
    fn maybe_expand(&self, p: Program) -> Program {
        if self.reference.get() {
            platodb_vm::intrinsic::expand(&p)
        } else {
            p
        }
    }

    fn body_of(&self, text: &str) -> Result<Body> {
        let c = self.compile_sql(text)?;
        Body::of(c, &|p| self.maybe_expand(p))
    }

    /// Compiles and verifies: SQLite's `sqlite3_prepare_v2`.
    pub fn prepare(&self, src: impl Into<Source>) -> Result<Statement<'_>> {
        let src = src.into();
        if self.block.get() == Block::Failed && !ends_block(&src) {
            return Err(aborted());
        }
        let r = self.prepare_now(src);
        self.guard(r)
    }

    fn prepare_now(&self, src: Source) -> Result<Statement<'_>> {
        let mut sql = None;
        // Chapter 22: the catalog it compiles against, for the check
        // before each run; read first, so a change made while it
        // compiles is caught too.
        let digest = self.catalog_digest()?;
        let body = match src {
            Source::Sql(text) => {
                self.idle()?;
                let b = self.body_of(&text)?;
                sql = Some(text);
                b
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
            sql,
            schema: self.schema.get(),
            message: None,
            usage: platodb_sql::take_usage(),
            digest,
        })
    }

    /// Chapter 18: several requests as one statement, in one transaction
    /// (spec 13.4.7). Each compiles as `prepare` would compile it, then
    /// the programs are linked into one, which is verified as a whole.
    /// Its arguments are the parts' arguments, in order. A part that is
    /// a host operation (CREATE, DROP, ANALYZE) cannot be one: 0A000.
    pub fn prepare_transaction(
        &self,
        parts: Vec<Source>,
    ) -> Result<Statement<'_>> {
        self.idle()?;
        let mut progs = Vec::new();
        for (n, src) in parts.iter().enumerate() {
            let p = match src {
                Source::Sql(text) => match self.compile_sql(text)? {
                    Compiled::Program(p) => self.maybe_expand(p),
                    _ => {
                        return Err(Error::Sql(SqlError {
                            code: "0A000",
                            msg: format!(
                                "request {} is not a program (CREATE, DROP, \
                                 ANALYZE, EXPLAIN): it cannot be part of a \
                                 transaction in platodb",
                                n + 1
                            ),
                            pos: None,
                        }));
                    }
                },
                src => self.compile(src)?,
            };
            progs.push(p);
        }
        let p = platodb_vm::link("transaction", &progs).map_err(|msg| {
            Error::Sql(SqlError {
                code: "0A000",
                msg,
                pos: None,
            })
        })?;
        let body = Body::Program(verified(p)?);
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
            sql: None,
            schema: self.schema.get(),
            message: None,
            // Not counted by the layout policy: it compiles no part again.
            usage: Vec::new(),
            digest: 0,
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
            Body::Host(h) => h.text(),
            Body::Lines(l, _) => l.join("\n") + "\n",
            Body::Analyze(_, l) => plan_text(l, None).join("\n") + "\n",
            Body::Txn(t) => format!("; {}\n", platodb_sql::ast::Stmt::Txn(*t)),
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

/// Makes an index's keyspace and writes the entry of every row of its
/// table (chapter 14), inside the caller's transaction.
fn fill_index(
    p: &Pager,
    ni: &NewIndex,
) -> std::result::Result<u64, StoreError> {
    let tks = catalog::require(p, &ni.table)?;
    let def = tks.table.clone().unwrap_or_default();
    let corrupt = |what: String| StoreError::Corrupt {
        page: tks.root,
        what,
    };
    let mut t = Table::parse(&def).map_err(|e| corrupt(e.msg))?;
    let ix =
        Index::parse(&ni.definition, &mut t).map_err(|e| corrupt(e.msg))?;
    let ks = catalog::create_table(
        p,
        &ni.name,
        &ni.key_types,
        "bytes",
        &ni.definition,
    )?;
    let (table, index) = (BTree::open(p, tks.root), BTree::open(p, ks.root));
    let mut c = Cursor::new(&table);
    c.first()?;
    let mut n = 0;
    while c.valid() {
        let (k, v) = (c.key().to_vec(), c.value()?);
        let (ik, iv) = ix.entry(&t, &k, &v).map_err(corrupt)?;
        if index.get(&ik)?.is_some() {
            return Err(StoreError::Catalog {
                code: "23505",
                msg: format!(
                    "could not create unique index \"{}\": key {} is \
                     duplicated",
                    ni.name,
                    show_key(&ik)
                ),
            });
        }
        index.put(&ik, &iv)?;
        n += 1;
        c.next()?;
    }
    Ok(n)
}

/// A graph's definition, from its row of `platodb_graph` (chapter 17).
fn graph_def(
    p: &Pager,
    name: &str,
) -> std::result::Result<Option<String>, StoreError> {
    let Some(ks) = catalog::lookup(p, GRAPH_TABLE)? else {
        return Ok(None);
    };
    let k = platodb_format::key::encode(&[Value::Text(name.into())]);
    let Some(v) = BTree::open(p, ks.root).get(&k)? else {
        return Ok(None);
    };
    match platodb_format::row::decode(&v) {
        Ok(cols) => match cols.into_iter().next() {
            Some(Value::Text(def)) => Ok(Some(def)),
            _ => Ok(None),
        },
        Err(e) => Err(StoreError::Corrupt {
            page: ks.root,
            what: format!("a row of {GRAPH_TABLE}: {e}"),
        }),
    }
}

/// The keys of a table's rows in `platodb_stat`: those whose first key
/// part is the table's name.
fn stat_keys(
    p: &Pager,
    root: u32,
    table: &str,
) -> std::result::Result<Vec<Vec<u8>>, StoreError> {
    let prefix = platodb_format::key::encode(&[Value::Text(table.into())]);
    let tree = BTree::open(p, root);
    let mut c = Cursor::new(&tree);
    c.seek(&prefix, platodb_store::cursor::Seek::Ge)?;
    let mut out = Vec::new();
    while c.valid() {
        let k = c.key().to_vec();
        match platodb_format::key::decode(&k) {
            Ok(parts)
                if parts.first().map(|x| &x.0)
                    == Some(&Value::Text(table.into())) =>
            {
                out.push(k)
            }
            _ => break,
        }
        c.next()?;
    }
    Ok(out)
}

/// A table's rows of `platodb_stat`, each in that table's column order.
fn stat_rows(
    p: &Pager,
    root: u32,
    table: &str,
) -> std::result::Result<Vec<Vec<Value>>, StoreError> {
    let stat_t = Table::parse(platodb_sql::stats::STAT_DEF).expect("a table");
    let tree = BTree::open(p, root);
    let mut out = Vec::new();
    for k in stat_keys(p, root, table)? {
        if let Some(v) = tree.get(&k)?
            && let Ok(r) = stat_t.decode(&k, &v)
        {
            out.push(r);
        }
    }
    Ok(out)
}

/// EXPLAIN QUERY PLAN's text: each line with its estimates, and after
/// a run (EXPLAIN ANALYZE) how often the line's instruction ran.
fn plan_text(lines: &[PlanLine], profile: Option<&[u64]>) -> Vec<String> {
    let mut out = Vec::new();
    if lines.is_empty() {
        out.push("no query: nothing to plan".to_string());
    }
    for l in lines {
        let actual = match (profile, l.pc) {
            (Some(p), Some(pc)) => {
                let n = p.get(pc as usize).copied().unwrap_or(0);
                // Chapter 19: a scan that folds its aggregates per group
                // runs its loop once a group, not once a row.
                let w = if l.text.contains("folded per group") {
                    "group"
                } else {
                    "row"
                };
                Some(format!("actual {n} {w}{}", if n == 1 { "" } else { "s" }))
            }
            _ => None,
        };
        out.push(match (l.est.is_empty(), actual) {
            (true, None) => l.text.clone(),
            (true, Some(a)) => format!("{} ({a})", l.text),
            (false, None) => format!("{} ({})", l.text, l.est),
            (false, Some(a)) => format!("{} ({}; {a})", l.text, l.est),
        });
    }
    out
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

/// A key for a message: its values if it decodes.
fn show_key(k: &[u8]) -> String {
    match platodb_format::key::decode(k) {
        Ok(parts) => {
            let s: Vec<String> =
                parts.iter().map(|(v, _)| v.to_string()).collect();
            format!("({})", s.join(", "))
        }
        Err(_) => format!("x'{}'", platodb_format::key::hex(k)),
    }
}

/// The host operations a SQL statement can be: no program runs.
#[derive(Debug, Clone)]
pub enum HostOp {
    CreateTable(NewTable),
    CreateIndex(NewIndex),
    Drop(Vec<String>, String),
    /// Chapter 15: ANALYZE these tables (none: all of them).
    Analyze(Vec<String>),
    /// Chapter 17: a property graph made or dropped.
    CreateGraph(NewGraph),
    DropGraph(String),
    /// Chapter 19: ALTER TABLE ... SET (layout = ...).
    SetLayout(SetLayout),
    /// Chapter 22: TRUNCATE these keyspaces; what it says it did.
    Truncate(Vec<String>, String),
    /// Chapter 22: ALTER TABLE ... ADD PRIMARY KEY.
    AddKey(AddKey),
}

impl HostOp {
    fn text(&self) -> String {
        match self {
            HostOp::CreateTable(t) => create_text(t),
            HostOp::CreateIndex(i) => format!(
                "; CREATE INDEX is a host operation, not a program:\n\
                 ; create keyspace {} ({}) -> (bytes)\n\
                 ; one entry per row of {}, in the same transaction\n\
                 ; definition: {}\n",
                i.name,
                i.key_types.replace(' ', ", "),
                i.table,
                i.definition
            ),
            HostOp::Drop(names, _) => format!(
                "; DROP is a host operation, not a program:\n\
                 ; drop keyspace {}\n",
                names.join(", ")
            ),
            HostOp::CreateGraph(g) => {
                let mut t = format!(
                    "; CREATE PROPERTY GRAPH is a host operation, not a \
                     program:\n\
                     ; put ('{}', definition) in {GRAPH_TABLE}\n",
                    g.name
                );
                for i in &g.indexes {
                    t.push_str(&format!(
                        "; create keyspace {} ({}) -> (bytes), one entry per \
                         row of {}\n",
                        i.name,
                        i.key_types.replace(' ', ", "),
                        i.table
                    ));
                }
                t.push_str(&format!("; definition: {}\n", g.definition));
                t
            }
            HostOp::DropGraph(n) => format!(
                "; DROP PROPERTY GRAPH is a host operation, not a program:\n\
                 ; delete ('{n}') from {GRAPH_TABLE}\n"
            ),
            HostOp::SetLayout(s) => {
                let copy = columns::copy_name(&s.table);
                let what = match (s.layout, &s.copy) {
                    (Layout::Columnar, None) => format!(
                        "; create keyspace {copy} (int, bytes) -> (bytes), \
                         one group per 1024 rows of {}\n",
                        s.table
                    ),
                    (Layout::Rows, Some(_)) => {
                        format!("; drop keyspace {copy}\n")
                    }
                    _ => String::new(),
                };
                format!(
                    "; ALTER TABLE is a host operation, not a program:\n\
                     {what}; definition: {}\n",
                    s.definition
                )
            }
            HostOp::Truncate(names, _) => format!(
                "; TRUNCATE is a host operation, not a program:\n\
                 ; empty keyspace {}: a new empty tree each, the old pages \
                 freed\n",
                names.join(", ")
            ),
            HostOp::AddKey(a) => format!(
                "; ALTER TABLE is a host operation, not a program:\n\
                 ; copy every row of {} into a new keyspace ({}) -> ({}), \
                 keyed by ({}), then drop the old one\n; definition: {}\n",
                a.table,
                a.key_types.replace(' ', ", "),
                a.value_types.replace(' ', ", "),
                a.columns.join(", "),
                a.definition
            ),
            HostOp::Analyze(names) => format!(
                "; ANALYZE is a host operation, not a program:\n\
                 ; read every row of {}, write its statistics to platodb_stat\n",
                if names.is_empty() {
                    "every table".to_string()
                } else {
                    names.join(", ")
                }
            ),
        }
    }
}

/// What a statement does when it steps.
enum Body {
    /// A verified program: SELECT, INSERT, and every other source.
    Program(VerifiedProgram),
    /// CREATE TABLE, CREATE INDEX, DROP: a host operation, done at the
    /// first step.
    Host(HostOp),
    /// EXPLAIN: the program's assembly, one line per row, and the
    /// program it explains (kept, though not run).
    Lines(Vec<String>, Option<Box<VerifiedProgram>>),
    /// EXPLAIN ANALYZE (chapter 15): the program, run at the first step
    /// with its instructions counted, then the plan's lines.
    Analyze(Box<VerifiedProgram>, Vec<PlanLine>),
    /// Chapter 22: BEGIN, COMMIT or ROLLBACK.
    Txn(TxnStmt),
}

impl Body {
    fn of(c: Compiled, expand: &dyn Fn(Program) -> Program) -> Result<Body> {
        Ok(match c {
            Compiled::Program(p) => Body::Program(verified(expand(p))?),
            Compiled::CreateTable(t) => Body::Host(HostOp::CreateTable(t)),
            Compiled::CreateIndex(i) => Body::Host(HostOp::CreateIndex(i)),
            Compiled::Drop(n, m) => Body::Host(HostOp::Drop(n, m)),
            Compiled::Analyze(n) => Body::Host(HostOp::Analyze(n)),
            Compiled::CreateGraph(g) => Body::Host(HostOp::CreateGraph(g)),
            Compiled::DropGraph(n) => Body::Host(HostOp::DropGraph(n)),
            Compiled::SetLayout(s) => Body::Host(HostOp::SetLayout(s)),
            Compiled::Truncate(n, m) => Body::Host(HostOp::Truncate(n, m)),
            Compiled::AddKey(a) => Body::Host(HostOp::AddKey(a)),
            Compiled::Txn(t) => Body::Txn(t),
            Compiled::Plan(p, lines, false) => {
                let p = verified(expand(p))?;
                Body::Lines(plan_text(&lines, None), Some(Box::new(p)))
            }
            Compiled::Plan(p, lines, true) => {
                Body::Analyze(Box::new(verified(expand(p))?), lines)
            }
            // The program EXPLAIN prints is verified, as it would be to
            // run: what you read is what would run.
            Compiled::Explain(inner) => match Body::of(*inner, expand)? {
                Body::Program(p) => {
                    let text = platodb_vm::disassemble(p.program());
                    let lines = text.lines().map(str::to_string).collect();
                    Body::Lines(lines, Some(Box::new(p)))
                }
                Body::Host(h) => {
                    let lines = h.text().lines().map(str::to_string).collect();
                    Body::Lines(lines, None)
                }
                Body::Txn(t) => {
                    let line = format!(
                        "; {} ends no program: it opens or closes a \
                         transaction block",
                        platodb_sql::ast::Stmt::Txn(t)
                    );
                    Body::Lines(vec![line], None)
                }
                lines => lines,
            },
        })
    }
}

/// A table, its indexes with their roots, and its own root.
type TableRoots = (Table, Vec<(Index, u32)>, u32);

enum State {
    /// Bound (or not yet), not yet run.
    Ready,
    /// In the middle of its run, which waits here between rows (boxed:
    /// a run with its cursors and sorters is the biggest state by far).
    Running(Box<Run>),
    /// EXPLAIN handing out its lines: the next one.
    Lines(usize),
    /// Its counts (boxed since chapter 23 added six: they made this
    /// variant much bigger than the others on a 32-bit target).
    Done(Box<Stats>),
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
    /// The SQL it was compiled from, to compile again if the schema
    /// changed since (chapter 14).
    sql: Option<String>,
    schema: u64,
    /// What a host operation did, once done.
    message: Option<String>,
    /// Chapter 19: how it uses each table, for the layout policy.
    usage: Vec<(String, Use)>,
    /// Chapter 22: the catalog it was compiled against (`catalog_digest`).
    digest: u32,
}

const EXPLAIN_COLUMNS: &[ResultCol] = &[];

impl Statement<'_> {
    /// The program it runs (for EXPLAIN, the program it explains). A
    /// CREATE TABLE has none.
    pub fn program(&self) -> &Program {
        match &self.body {
            Body::Program(p) => p.program(),
            Body::Lines(_, Some(p)) | Body::Analyze(p, _) => p.program(),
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
        matches!(self.body, Body::Lines(..) | Body::Analyze(..))
    }

    /// The table a CREATE TABLE statement makes.
    pub fn creates(&self) -> Option<&NewTable> {
        match &self.body {
            Body::Host(HostOp::CreateTable(t)) => Some(t),
            _ => None,
        }
    }

    /// True for a host operation: CREATE TABLE, CREATE INDEX, DROP.
    /// Chapter 22: and BEGIN, COMMIT, ROLLBACK, which run no program
    /// either.
    pub fn is_host(&self) -> bool {
        matches!(self.body, Body::Host(_) | Body::Txn(_))
    }

    /// Chapter 22: the transaction statement it is, if it is one.
    pub fn txn_stmt(&self) -> Option<TxnStmt> {
        match self.body {
            Body::Txn(t) => Some(t),
            _ => None,
        }
    }

    /// What a host operation did, after its step.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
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
        if self.db.block.get() == Block::Failed
            && !matches!(self.body, Body::Txn(_))
        {
            return Err(aborted());
        }
        let r = self.step_now();
        self.db.guard(r)
    }

    fn step_now(&mut self) -> Result<bool> {
        self.row.clear();
        // Prepared under an older schema (an index made or dropped
        // since): compiled again, as SQLite does on SQLITE_SCHEMA.
        self.refresh()?;
        // Chapter 19: the layout policy sees each run of a query or a
        // write before it starts; if it changes a layout, the statement
        // compiles again, and this run already uses the new one.
        if let (State::Ready, Body::Program(_)) = (&self.state, &self.body)
            && !self.usage.is_empty()
            && self.db.observe(&self.usage)
        {
            self.refresh()?;
        }
        if let (State::Ready, Body::Analyze(..)) = (&self.state, &self.body) {
            self.explain_analyze()?;
        }
        // Chapter 22: the run's transaction opened here, and the catalog
        // checked in it (compiled again if another connection changed
        // it); the program's own `begin` then finds it open.
        if let (State::Ready, Body::Program(_)) = (&self.state, &self.body) {
            self.check_catalog()?;
        }
        if let State::Ready = self.state {
            self.state = match &self.body {
                Body::Lines(..) => State::Lines(0),
                Body::Analyze(..) => unreachable!("run above"),
                Body::Txn(t) => {
                    let tag = self.db.transaction(*t)?;
                    self.message = Some(tag.to_string());
                    State::Done(Box::default())
                }
                Body::Host(h) => {
                    let msg = match h {
                        HostOp::CreateTable(t) => {
                            self.db.create_table(t)?;
                            let list = |s: &str| s.replace(' ', ", ");
                            format!(
                                "created table {} ({}) -> ({})",
                                t.name,
                                list(&t.key_types),
                                list(&t.value_types)
                            )
                        }
                        HostOp::CreateIndex(i) => {
                            let n = self.db.create_index(i)?;
                            format!(
                                "created index {} on {}, {n} {}",
                                i.name,
                                i.table,
                                if n == 1 { "entry" } else { "entries" }
                            )
                        }
                        HostOp::Drop(names, m) => {
                            self.db.drop_all(names)?;
                            m.clone()
                        }
                        HostOp::Analyze(names) => self.db.analyze(names)?,
                        HostOp::CreateGraph(g) => {
                            let n = self.db.create_graph(g)?;
                            let mut m =
                                format!("created property graph {}", g.name);
                            for (i, n) in g.indexes.iter().zip(n) {
                                m.push_str(&format!(
                                    ", index {} on {} ({n} {})",
                                    i.name,
                                    i.table,
                                    if n == 1 { "entry" } else { "entries" }
                                ));
                            }
                            m
                        }
                        HostOp::DropGraph(n) => {
                            self.db.drop_graph(n)?;
                            format!("dropped property graph {n}")
                        }
                        HostOp::SetLayout(s) => self.db.set_layout(s)?,
                        HostOp::Truncate(names, m) => {
                            self.db.truncate(names)?;
                            m.clone()
                        }
                        HostOp::AddKey(a) => self.db.add_key(a)?,
                    };
                    self.message = Some(msg);
                    State::Done(Box::default())
                }
                Body::Program(p) => {
                    self.db.idle()?;
                    let mut inner = self.db.host.borrow_mut();
                    let mut host = RunHost {
                        inner: &mut **inner,
                        db: self.db,
                    };
                    let r = Run::new(&p.verified(), &self.args, &mut host);
                    match r {
                        Ok(r) => State::Running(Box::new(r)),
                        Err(e) => {
                            self.state = State::Done(Box::default());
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
                    let mut inner = self.db.host.borrow_mut();
                    let mut host = RunHost {
                        inner: &mut **inner,
                        db: self.db,
                    };
                    run.resume(p.program(), &mut pager, &mut host, false)
                };
                match r {
                    Ok(Some(row)) => {
                        self.row = row;
                        Ok(true)
                    }
                    Ok(None) => {
                        *self.db.busy.borrow_mut() = None;
                        self.state = State::Done(Box::new(run.stats()));
                        // Chapter 22: a transaction opened for the
                        // catalog check that the program never began.
                        let mut p = self.db.pager.borrow_mut();
                        if p.txn() != Txn::None && !p.held() {
                            p.commit()?;
                        }
                        Ok(false)
                    }
                    Err(e) => {
                        *self.db.busy.borrow_mut() = None;
                        self.state = State::Done(Box::new(run.stats()));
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
                        self.state = State::Done(Box::default());
                        Ok(false)
                    }
                }
            }
            _ => Ok(false),
        }
    }

    /// Chapter 22: opens the transaction the program will begin, read or
    /// write, and compares the catalog in it with the one the statement
    /// was compiled against; a SQL statement compiles again if they
    /// differ. If the transaction cannot open here (the writer lock is
    /// busy, the snapshot is stale), the program's `begin` meets the
    /// same refusal and reports it at its instruction, as before.
    fn check_catalog(&mut self) -> Result<()> {
        let Body::Program(p) = &self.body else {
            return Ok(());
        };
        let Some(write) = begins(p.program()) else {
            return Ok(());
        };
        self.db.idle()?;
        let opened = {
            let p = self.db.pager.borrow();
            let was = p.txn();
            let r = if write { p.begin_write() } else { p.begin() };
            match r {
                Ok(()) => Some(was),
                // The program's own `begin` waits or refuses as it should,
                // and names its instruction (a read-only file, chapter 21).
                Err(
                    StoreError::Busy { .. }
                    | StoreError::Snapshot
                    | StoreError::ReadOnly,
                ) => None,
                // Chapter 24: any other failure (a disk that failed, a
                // page that does not check) is the statement's error. Left
                // to the program's `begin`, it showed only as "an earlier
                // write or sync failed": the first error was lost.
                Err(e) => return Err(e.into()),
            }
        };
        let Some(was) = opened else {
            return Ok(());
        };
        let check = self.db.catalog_digest().and_then(|d| {
            if d != self.digest
                && let Some(sql) = &self.sql
            {
                self.body = self.db.body_of(sql)?;
                self.usage = platodb_sql::take_usage();
                self.schema = self.db.schema.get();
                self.digest = d;
            }
            Ok(())
        });
        if check.is_err() && was == Txn::None && !self.db.pager.borrow().held()
        {
            self.db.pager.borrow_mut().rollback()?;
        }
        check
    }

    fn refresh(&mut self) -> Result<()> {
        if let (State::Ready, Some(sql)) = (&self.state, &self.sql)
            && self.schema != self.db.schema.get()
        {
            self.digest = self.db.catalog_digest()?;
            self.body = self.db.body_of(sql)?;
            self.usage = platodb_sql::take_usage();
            self.schema = self.db.schema.get();
        }
        Ok(())
    }

    /// EXPLAIN ANALYZE: the whole run, its rows thrown away and each
    /// instruction counted; then the plan's lines with the counts, and
    /// a line with the run's own counts. The statement then hands out
    /// the lines, as EXPLAIN does.
    fn explain_analyze(&mut self) -> Result<()> {
        let Body::Analyze(p, lines) = &self.body else {
            return Ok(());
        };
        self.db.idle()?;
        let before = self.db.page_fetches();
        let mut inner = self.db.host.borrow_mut();
        let mut host = RunHost {
            inner: &mut **inner,
            db: self.db,
        };
        let mut run = Run::new(&p.verified(), &self.args, &mut host)
            .map_err(Error::Vm)?;
        run.set_profile(true);
        loop {
            let r = {
                let mut pager = self.db.pager.borrow_mut();
                run.resume(p.program(), &mut pager, &mut host, false)
            };
            match r {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => return Err(Error::Vm(e)),
            }
        }
        let s = run.stats();
        let fetches = self.db.page_fetches() - before;
        let mut text = plan_text(lines, run.profile());
        let n = |n: u64, w: &str| {
            if n == 1 {
                format!("1 {w}")
            } else if w == "page fetch" {
                format!("{n} page fetches")
            } else {
                format!("{n} {w}s")
            }
        };
        let mut last = format!(
            "run: {}, {}, {}",
            n(s.rows, "row"),
            n(s.steps, "instruction"),
            n(fetches, "page fetch")
        );
        if s.json_items > 0 {
            last.push_str(&format!(", {}", n(s.json_items, "path item")));
        }
        if s.edges > 0 {
            last.push_str(&format!(", {} expanded", n(s.edges, "edge")));
        }
        if s.groups > 0 {
            last.push_str(&format!(
                ", {} ({} read, {} skipped by zone maps, {})",
                n(s.groups, "group"),
                n(s.chunks, "chunk"),
                n(s.zone_skips, "filter"),
                n(s.values, "value")
            ));
        }
        if s.hashed > 0 {
            last.push_str(&format!(
                ", {} pairs hashed in {} {}",
                s.hashed,
                s.hash_batches,
                if s.hash_batches == 1 {
                    "batch"
                } else {
                    "batches"
                }
            ));
        }
        text.push(last);
        drop(inner);
        let Body::Analyze(p, _) =
            std::mem::replace(&mut self.body, Body::Lines(Vec::new(), None))
        else {
            unreachable!("checked above");
        };
        self.body = Body::Lines(text, Some(p));
        Ok(())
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
            State::Done(s) => Some(**s),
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
            // Chapter 22: in a block the transaction is the block's.
            if self.db.block.get() != Block::None {
                r.forget();
            }
            // A rollback that fails leaves the pager unusable (chapter 8),
            // and every later call reports that; nothing to add here.
            let _ = r.abandon(&mut self.db.pager.borrow_mut());
            *self.db.busy.borrow_mut() = None;
            self.state = State::Done(Box::new(r.stats()));
        }
    }

    /// Done with the statement (`sqlite3_finalize`); dropping it does the
    /// same, so Rust cannot leak one. A run in the middle rolls back.
    pub fn finalize(mut self) {
        self.abandon();
    }
}

/// Chapter 22: whether a statement's source is COMMIT or ROLLBACK, the
/// only statements a failed transaction block takes.
fn ends_block(src: &Source) -> bool {
    match src {
        Source::Sql(t) => matches!(
            platodb_sql::parse(t),
            Ok(platodb_sql::ast::Stmt::Txn(
                TxnStmt::Commit | TxnStmt::Rollback
            ))
        ),
        _ => false,
    }
}

/// Chapter 22: the transaction a program begins, if any: Some(true) for
/// a write (a `begin write` anywhere), Some(false) for a read.
fn begins(p: &Program) -> Option<bool> {
    let mut found = None;
    for ins in &p.code {
        if ins.op == platodb_vm::op::Op::Begin {
            let write = ins.a[0] == 1;
            found = Some(found.unwrap_or(false) || write);
        }
    }
    found
}

/// `1 scan`, `2 scans`.
fn plural(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}
