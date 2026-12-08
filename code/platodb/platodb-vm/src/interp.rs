//! The interpreter (spec 11.1): a program counter, the registers, the
//! cursors, and a loop that fetches the instruction the counter names,
//! moves the counter on and does what the instruction says.
//!
//! Chapter 9 checked at run time that a register only takes values of
//! its declared type, a cursor is open and on a key before it is read,
//! and writes happen only in a write transaction. Chapter 11's verifier
//! proves those rules before a run, so `run` takes a `Verified` program
//! and skips the checks; `run_unverified` keeps them, for experiments
//! and for comparing the two. What only the data decides (the type of a
//! column read from a row, overflow, a duplicate key) is checked in both.
//! Every run has fuel (spec 11.10): a budget of instructions from the
//! host, metered unless the verifier proved a smaller bound.
//!
//! Chapter 12: each cursor names a keyspace, and when a transaction
//! begins the machine looks every name up in the file's catalog, in the
//! transaction's own snapshot. A keyspace the catalog does not have is an
//! error at the first `open` of a cursor on it (42P01), since only the
//! data can say whether it exists.
//!
//! Chapter 13: a run can stop after each row and go on later. `emit`
//! hands control back with the row, and the machine's state (counter,
//! registers, transaction, and each cursor's position without its tree)
//! waits in a `Run` until the caller asks for the next row: SQLite's
//! `sqlite3_step`. `run` is that loop, to the end.
//!
//! Chapter 14: a cursor may be a sorter (`sort.rs`), which lives in the
//! run, not in a tree; the first intrinsic, `index_seek`; and `fail`,
//! which raises a constraint's error.
//!
//! Chapter 15: a cursor may be a hash table (`hash.rs`), the build side
//! of a hash join, with `next_batch` for one that spilled; and a run can
//! count how often each instruction ran (a profile), which is how
//! EXPLAIN ANALYZE learns the rows each step of a plan really made.
//!
//! Chapter 17: the second intrinsic, `expand`, which copies all the
//! edges of one vertex into a sorter in one dispatch, and pays fuel for
//! each edge it copies.
//!
//! Chapter 23: a run whose program has executed enough instructions
//! switches to compiled code (`jit.rs`, `exec_compiled`), which hands
//! back to `one` every instruction it does not compile.

use crate::colscan::ColScan;
use crate::disasm::instr_text;
use crate::eval::{self, Fault, fault};
use crate::group::{Groups, parse_run};
use crate::hash::HashTable;
use crate::host::{Host, splitmix64};
use crate::jit::{self, Code, Counter, Plan, Tier};
use crate::jsonpath::Path;
use crate::op::{Arg, Instr, Op};
use crate::program::{Mode, Program, Type, top_of};
use crate::sort::Sorter;
use crate::verify::Verified;
use platodb_format::key::MAX_KEY_LEN;
use platodb_format::value::canonical_float;
use platodb_format::{Value, key, row};
use platodb_store::catalog::{self, CATALOG, KV};
use platodb_store::columns;
use platodb_store::{BTree, Cursor, Pager, Parked, Seek, StoreError, Txn};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Spec 3.5: the longest value a register may hold as a row.
pub const MAX_VALUE_LEN: usize = 1_000_000_000;

/// What a run did, in counts that are the same on every machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Instructions executed.
    pub steps: u64,
    /// Rows emitted.
    pub rows: u64,
    /// Keys put, inserted or deleted.
    pub changes: u64,
    /// Run-time checks made that could stop the program with an error:
    /// types, cursors, transactions, fuel (chapter 11 counts them).
    pub checks: u64,
    /// Of those, the checks of the fuel: one per instruction, when the
    /// verifier found no bound within the budget.
    pub fuel_checks: u64,
    /// Chapter 14: pairs put into sorters, the sorted runs they spilled
    /// to scratch files, and the pages of those files written and read.
    pub sorted: u64,
    pub sort_runs: u64,
    pub sort_pages_written: u64,
    pub sort_pages_read: u64,
    /// Chapter 15: pairs put into hash tables, the most batches one of
    /// them used (1 if it fit in memory), and the pages of its scratch
    /// files written and read.
    pub hashed: u64,
    pub hash_batches: u64,
    pub hash_pages_written: u64,
    pub hash_pages_read: u64,
    /// Chapter 16: the items JSON paths selected from documents.
    pub json_items: u64,
    /// Chapter 17: the edges `expand` copied into sorters.
    pub edges: u64,
    /// Chapter 19: the groups column cursors stood on, the chunks they
    /// decoded, the filters a zone map answered without a chunk, and
    /// the values the column instructions went through.
    pub groups: u64,
    pub chunks: u64,
    pub zone_skips: u64,
    pub values: u64,
    /// Chapter 23: rows put into group tables (hash aggregation), the
    /// hash lookups among them, and the groups made; the pairs top-N
    /// sorters dropped.
    pub grouped: u64,
    pub group_probes: u64,
    pub groups_made: u64,
    pub sort_dropped: u64,
    /// Chapter 23: instructions run as compiled code (included in
    /// `steps`), and the times the run entered compiled code.
    pub compiled: u64,
    pub entries: u64,
    /// Chapter 22: the changes made through the program's first write
    /// cursor: for a SQL INSERT, UPDATE or DELETE, whose first write
    /// cursor is its table's, the rows it wrote (the server's command
    /// tag, `UPDATE 1`), without the index entries `changes` counts.
    pub written: u64,
}

/// An error a program can see: a SQLSTATE where one fits, the message,
/// and the instruction that raised it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmError {
    pub code: Option<&'static str>,
    pub msg: String,
    /// Index and text of the failing instruction; None before the first.
    pub at: Option<(usize, String)>,
}

impl fmt::Display for VmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(code) = self.code {
            write!(f, "error {code}: ")?;
        }
        if let Some((i, text)) = &self.at {
            write!(f, "instruction {i} ({text}): ")?;
        }
        write!(f, "{}", self.msg)
    }
}

impl std::error::Error for VmError {}

impl From<StoreError> for Fault {
    fn from(e: StoreError) -> Fault {
        Fault {
            code: e.sqlstate(),
            msg: e.to_string(),
        }
    }
}

/// Why `exec` handed control back to `drive`: the instructions that
/// need the pager for themselves, beyond the cursors, and `emit`, which
/// hands a row to the caller (chapter 13).
enum Stop {
    Halt,
    /// `emit` of registers `a` to `a + n - 1`.
    Row(usize, usize),
    Begin(Mode),
    Commit,
    Rollback,
}

/// A cursor as the interpreter keeps it (spec 2.3).
enum Cur<'t> {
    Closed,
    /// Open on a built-in keyspace (`kv`, `catalog`) whose tree the file
    /// does not have yet: no keys at all.
    Empty,
    Open(Cursor<'t>),
    /// A sorter or a hash table: its pairs are in `Machine::temps`
    /// (chapters 14 and 15).
    Temp,
}

/// A cursor while the run waits between two rows: `Cur` without the
/// tree it borrows.
enum Slot {
    Closed,
    Empty,
    Parked(Parked),
    Temp,
}

/// What a sorter, hash table or item cursor holds (chapters 14, 15
/// and 16).
enum Temp {
    Sort(Sorter),
    Hash(HashTable),
    Items(Items),
    /// Chapter 19: a column cursor's group, chunks and selection.
    Cols(ColScan),
    /// Chapter 23: a group table (hash aggregation).
    Group(Groups),
}

/// An item cursor (chapter 16, spec 2.3.3): its path, parsed once, and
/// the items `json_path` last found with it, copied out of the document
/// so that the register may change while the cursor is read.
struct Items {
    path: Path,
    list: Vec<Vec<u8>>,
    /// The item the cursor stands on; None before the first and after
    /// the last.
    at: Option<usize>,
}

/// Where a cursor's keyspace is, as the catalog said when the
/// transaction began (spec 5.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Root {
    /// No keyspace of that name: `open` fails with 42P01.
    Missing,
    /// A built-in keyspace with no tree yet.
    Empty,
    At(u32),
    /// Chapter 19: a table's column copy (spec 5.7), which only the
    /// column instructions read and write.
    Columns(u32),
}

/// One run of one program, paused between rows (chapter 13): everything
/// the machine needs to go on, and nothing borrowed, so the caller can
/// keep it while it does other things with the row.
pub struct Run {
    /// The program it runs: its name and the sizes of its arrays, to
    /// catch a caller that resumes it with another one.
    shape: (String, usize, usize, usize),
    checked: bool,
    fuel: Option<u64>,
    budget: u64,
    regs: Vec<Value>,
    pc: usize,
    txn: Option<Mode>,
    roots: Vec<Root>,
    /// Each cursor's state between two calls; empty while none is open.
    parked: Vec<Slot>,
    /// Per cursor, the sorter or hash table it is, while open.
    temps: Vec<Option<Temp>>,
    /// Chapter 15: how many times each instruction ran, if asked.
    profile: Option<Vec<u64>>,
    stats: Stats,
    now: Option<i64>,
    rng: Option<u64>,
    ended: bool,
    jit: Jit,
}

/// Chapter 23: a run's side of the JIT: when to compile, the program's
/// counter and module (shared with its prepared statement), and the
/// compiled code once the run has switched to it.
struct Jit {
    tier: Option<Tier>,
    counter: Arc<Counter>,
    /// The run's own steps at which to switch; u64::MAX: never.
    at: u64,
    code: Option<(Box<dyn Code>, Arc<Plan>)>,
}

impl Jit {
    fn off() -> Jit {
        Jit {
            tier: None,
            counter: Arc::default(),
            at: u64::MAX,
            code: None,
        }
    }
}

struct Machine<'p, 'h> {
    p: &'p Program,
    /// The program was not verified: check every rule as it runs.
    checked: bool,
    /// Instructions the run may still execute, or None when the verifier
    /// proved that it cannot run out (spec 11.10).
    fuel: Option<u64>,
    /// The host's budget, for the message when the fuel runs out.
    budget: u64,
    regs: Vec<Value>,
    pc: usize,
    txn: Option<Mode>,
    /// Per cursor: its keyspace's tree, looked up at `begin`.
    roots: Vec<Root>,
    parked: Vec<Slot>,
    temps: Vec<Option<Temp>>,
    profile: Option<Vec<u64>>,
    stats: Stats,
    trace: bool,
    host: &'h mut dyn Host,
    /// The run's time, asked of the host once, at the first `now`.
    now: Option<i64>,
    /// The random generator's state, seeded by the host once.
    rng: Option<u64>,
    jit: Jit,
}

/// Runs a verified program on the database behind `pager`. `args` fill
/// the parameter registers; `host` answers `now` and `random` and sets
/// the fuel; `out` receives every emitted row. If the program fails, its
/// open transaction is rolled back and nothing it wrote remains.
pub fn run(
    v: &Verified<'_>,
    pager: &mut Pager,
    args: &[Value],
    host: &mut dyn Host,
    trace: bool,
    out: &mut dyn FnMut(&[Value]),
) -> Result<Stats, VmError> {
    let mut r = Run::new(v, args, host)?;
    to_end(&mut r, v.program(), pager, host, trace, out)
}

fn to_end(
    r: &mut Run,
    p: &Program,
    pager: &mut Pager,
    host: &mut dyn Host,
    trace: bool,
    out: &mut dyn FnMut(&[Value]),
) -> Result<Stats, VmError> {
    while let Some(row) = r.resume(p, pager, host, trace)? {
        out(&row);
    }
    Ok(r.stats)
}

/// Runs a program that was not verified, with chapter 9's checks: a
/// broken rule is an error of the run, at the instruction that broke it.
pub fn run_unverified(
    p: &Program,
    pager: &mut Pager,
    args: &[Value],
    host: &mut dyn Host,
    trace: bool,
    out: &mut dyn FnMut(&[Value]),
) -> Result<Stats, VmError> {
    let mut r = Run::unverified(p, args, host)?;
    to_end(&mut r, p, pager, host, trace, out)
}

impl Run {
    /// A run of a verified program, before its first instruction: the
    /// arguments in their registers, the fuel from the host.
    pub fn new(
        v: &Verified<'_>,
        args: &[Value],
        host: &mut dyn Host,
    ) -> Result<Run, VmError> {
        let budget = host.fuel();
        // A proven bound within the budget: the fuel cannot run out.
        let fuel = match v.bound() {
            Some(b) if b <= budget => None,
            _ => Some(budget),
        };
        let mut r = Run::start(v.program(), false, budget, fuel, args, host)?;
        // Chapter 23: only a verified program is ever compiled.
        r.set_tier(jit::tier(), v.counter());
        Ok(r)
    }

    /// Chapter 23: compile after `tier.after` instructions of the
    /// program (counting its earlier runs, through `counter`), or never.
    pub fn set_tier(&mut self, tier: Option<Tier>, counter: Arc<Counter>) {
        let at = match tier {
            None => u64::MAX,
            Some(_) if counter.ready() => 0,
            Some(t) => t
                .after
                .saturating_sub(counter.steps.load(Ordering::Relaxed)),
        };
        self.jit = Jit {
            tier,
            counter,
            at,
            code: None,
        };
    }

    /// A run of a program that was not verified, with chapter 9's
    /// checks at every step.
    pub fn unverified(
        p: &Program,
        args: &[Value],
        host: &mut dyn Host,
    ) -> Result<Run, VmError> {
        let budget = host.fuel();
        Run::start(p, true, budget, Some(budget), args, host)
    }

    fn start(
        p: &Program,
        checked: bool,
        budget: u64,
        fuel: Option<u64>,
        args: &[Value],
        host: &mut dyn Host,
    ) -> Result<Run, VmError> {
        let r = Run {
            shape: shape(p),
            checked,
            fuel,
            budget,
            regs: vec![Value::Null; p.regs.len()],
            pc: 0,
            txn: None,
            roots: vec![Root::Missing; p.cursors.len()],
            parked: Vec::new(),
            temps: (0..p.cursors.len()).map(|_| None).collect(),
            profile: None,
            stats: Stats::default(),
            now: None,
            rng: None,
            ended: false,
            jit: Jit::off(),
        };
        let mut m = Machine::from_run(r, p, host, false);
        m.arguments(args)?;
        Ok(m.into_run())
    }

    /// Runs on to the next `emit` and returns its row, or None when the
    /// program has ended. The program, the pager and the host must be
    /// those the run started with. An error ends the run and rolls its
    /// open transaction back (spec 11.8); later calls return None.
    pub fn resume(
        &mut self,
        p: &Program,
        pager: &mut Pager,
        host: &mut dyn Host,
        trace: bool,
    ) -> Result<Option<Vec<Value>>, VmError> {
        if self.ended {
            return Ok(None);
        }
        assert!(self.shape == shape(p), "a run resumed with another program");
        let r = std::mem::replace(self, Run::finished());
        let mut m = Machine::from_run(r, p, host, trace);
        let result = m.drive(pager);
        if result.is_err() && pager.txn() != Txn::None {
            pager.rollback().map_err(|e| m.error(None, e.into()))?;
        }
        *self = m.into_run();
        if !matches!(result, Ok(Some(_))) {
            self.ended = true;
            self.parked.clear();
            self.temps.clear();
            self.count_steps();
        }
        result
    }

    /// Chapter 23: the run's interpreted instructions go to its
    /// program's counter, which decides when later runs compile.
    fn count_steps(&mut self) {
        let n = self.stats.steps - self.stats.compiled;
        self.jit.counter.steps.fetch_add(n, Ordering::Relaxed);
        let s = &self.stats;
        jit::count_run(s.steps, s.compiled, s.entries);
        self.jit.code = None;
    }

    /// Ends a run before its program did (`reset` or `finalize` of a
    /// statement in the middle of its rows): its open transaction is
    /// rolled back, as if the run had failed there (spec 13.3).
    pub fn abandon(&mut self, pager: &mut Pager) -> Result<(), VmError> {
        let open = !self.ended && self.txn.is_some();
        self.ended = true;
        self.parked.clear();
        self.temps.clear();
        if open && pager.txn() != Txn::None {
            pager.rollback().map_err(|e| VmError {
                code: e.sqlstate(),
                msg: e.to_string(),
                at: None,
            })?;
        }
        Ok(())
    }

    /// Chapter 22: ends a run before its program did, leaving its
    /// transaction to its owner: inside a transaction block (spec
    /// 12.6) the snapshot and the writes are the block's, not the
    /// statement's, and a query closed early must not roll them back.
    pub fn forget(&mut self) {
        self.ended = true;
        self.parked.clear();
        self.temps.clear();
    }

    /// The counts so far: final once the run has ended.
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Chapter 15: count how often each instruction runs, from now on.
    pub fn set_profile(&mut self, on: bool) {
        self.profile = on.then(|| vec![0; self.shape.1]);
    }

    /// How often each instruction ran, if the run counts.
    pub fn profile(&self) -> Option<&[u64]> {
        self.profile.as_deref()
    }

    /// Whether the run is over (it halted, failed or was abandoned).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Whether the run holds a transaction open between two rows.
    pub fn in_transaction(&self) -> bool {
        !self.ended && self.txn.is_some()
    }

    fn finished() -> Run {
        Run {
            shape: (String::new(), 0, 0, 0),
            checked: false,
            fuel: None,
            budget: 0,
            regs: Vec::new(),
            pc: 0,
            txn: None,
            roots: Vec::new(),
            parked: Vec::new(),
            temps: Vec::new(),
            profile: None,
            stats: Stats::default(),
            now: None,
            rng: None,
            ended: true,
            jit: Jit::off(),
        }
    }
}

fn shape(p: &Program) -> (String, usize, usize, usize) {
    (p.name.clone(), p.code.len(), p.regs.len(), p.cursors.len())
}

impl<'p, 'h> Machine<'p, 'h> {
    fn from_run(
        r: Run,
        p: &'p Program,
        host: &'h mut dyn Host,
        trace: bool,
    ) -> Machine<'p, 'h> {
        Machine {
            p,
            checked: r.checked,
            fuel: r.fuel,
            budget: r.budget,
            regs: r.regs,
            pc: r.pc,
            txn: r.txn,
            roots: r.roots,
            parked: r.parked,
            temps: r.temps,
            profile: r.profile,
            stats: r.stats,
            trace,
            host,
            now: r.now,
            rng: r.rng,
            jit: r.jit,
        }
    }

    fn into_run(self) -> Run {
        Run {
            shape: shape(self.p),
            checked: self.checked,
            fuel: self.fuel,
            budget: self.budget,
            regs: self.regs,
            pc: self.pc,
            txn: self.txn,
            roots: self.roots,
            parked: self.parked,
            temps: self.temps,
            profile: self.profile,
            stats: self.stats,
            now: self.now,
            rng: self.rng,
            ended: false,
            jit: self.jit,
        }
    }

    /// The arguments into the parameter registers (spec 2.2).
    fn arguments(&mut self, args: &[Value]) -> Result<(), VmError> {
        let p = self.p;
        let m = self;
        let params: Vec<usize> =
            (0..p.regs.len()).filter(|&r| p.regs[r].param).collect();
        if args.len() != params.len() {
            let msg = format!(
                "the program takes {} arguments, found {}",
                params.len(),
                args.len()
            );
            return Err(m.error(None, Fault { code: None, msg }));
        }
        // Arguments come from outside: their types are checked always.
        for (r, v) in params.into_iter().zip(args) {
            m.set_data(r, v.clone()).map_err(|f| m.error(None, f))?;
        }
        Ok(())
    }

    fn error(&self, at: Option<usize>, f: Fault) -> VmError {
        VmError {
            code: f.code,
            msg: f.msg,
            at: at.map(|i| (i, instr_text(&self.p.code[i]))),
        }
    }

    /// One transaction at a time: its cursors live in this loop body
    /// and are gone when it ends, so no cursor outlives its transaction
    /// (spec 2.3), and the pager is free again for commit and rollback.
    /// At an `emit` the cursors are parked and the row goes back to the
    /// caller; the next call opens the trees again and goes on.
    fn drive(
        &mut self,
        pager: &mut Pager,
    ) -> Result<Option<Vec<Value>>, VmError> {
        loop {
            let stop = {
                // One tree per cursor: two cursors on one keyspace share
                // its root, and every write is seen by both (spec 2.3).
                let trees: Vec<Option<BTree>> = self
                    .roots
                    .iter()
                    .map(|r| match (self.txn, r) {
                        (Some(_), Root::At(root) | Root::Columns(root)) => {
                            Some(BTree::open(pager, *root))
                        }
                        _ => None,
                    })
                    .collect();
                let mut cursors = self.unpark(&trees);
                let r = self.exec(&trees, &mut cursors);
                if let Ok(Stop::Row(..)) = r {
                    self.parked = cursors.into_iter().map(park).collect();
                }
                r?
            };
            let at = Some(self.pc - 1);
            // A sorter lives no longer than its transaction, like every
            // cursor (spec 2.3.1).
            if !matches!(stop, Stop::Row(..)) {
                self.retire_temps();
            }
            let done = match stop {
                Stop::Row(a, n) => {
                    return Ok(Some(self.regs[a..a + n].to_vec()));
                }
                Stop::Begin(mode) => self.begin(pager, mode),
                Stop::Commit => pager.commit().map(|_| ()),
                Stop::Rollback => pager.rollback(),
                Stop::Halt if self.txn.is_some() => pager.commit().map(|_| ()),
                Stop::Halt => Ok(()),
            };
            done.map_err(|e| self.error(at, e.into()))?;
            match stop {
                Stop::Halt => return Ok(None),
                Stop::Commit | Stop::Rollback => self.txn = None,
                _ => {}
            }
        }
    }

    /// The cursors as the last `emit` left them, back on their trees; all
    /// closed at the start of a transaction.
    fn unpark<'t>(&mut self, trees: &'t [Option<BTree<'t>>]) -> Vec<Cur<'t>> {
        if self.parked.is_empty() {
            return self.p.cursors.iter().map(|_| Cur::Closed).collect();
        }
        self.parked
            .drain(..)
            .enumerate()
            .map(|(i, s)| match (s, trees[i].as_ref()) {
                (Slot::Parked(pk), Some(t)) => Cur::Open(Cursor::resume(t, pk)),
                (Slot::Empty, _) => Cur::Empty,
                (Slot::Temp, _) => Cur::Temp,
                _ => Cur::Closed,
            })
            .collect()
    }

    fn begin(&mut self, pager: &Pager, mode: Mode) -> Result<(), StoreError> {
        let uses_kv = self.p.cursors.iter().any(|c| c.keyspace == KV);
        match mode {
            Mode::Read
            | Mode::Sort
            | Mode::Hash
            | Mode::Items
            | Mode::Columns
            | Mode::Group => pager.begin()?,
            Mode::Write => {
                pager.begin_write()?;
                // Chapter 5's tree is made by the first write transaction
                // of a program that uses it, as `kv put` does (spec 8.2.9).
                if uses_kv && pager.header().kv_root == 0 {
                    let t = BTree::create(pager)?;
                    pager.update_header(|h| h.kv_root = t.root());
                }
            }
        }
        // Names to roots, in this transaction's snapshot: a keyspace
        // another connection made or dropped before it began is seen,
        // one made after it is not (spec 5.1).
        for (i, c) in self.p.cursors.iter().enumerate() {
            if c.mode.is_temp() {
                continue;
            }
            self.roots[i] = match catalog::lookup(pager, &c.keyspace)? {
                None => Root::Missing,
                Some(ks) if ks.root == 0 => Root::Empty,
                Some(ks)
                    if ks
                        .table
                        .as_deref()
                        .and_then(columns::copy_of)
                        .is_some() =>
                {
                    Root::Columns(ks.root)
                }
                Some(ks) => Root::At(ks.root),
            };
        }
        self.txn = Some(mode);
        Ok(())
    }

    /// The fetch-execute loop, until an instruction needs the pager.
    fn exec<'t>(
        &mut self,
        trees: &'t [Option<BTree<'t>>],
        cur: &mut [Cur<'t>],
    ) -> Result<Stop, VmError> {
        loop {
            // Chapter 23: hot enough to compile (one compare a step).
            if self.stats.steps >= self.jit.at && self.tier_up() {
                return self.exec_compiled(trees, cur);
            }
            if let Some(stop) = self.one(trees, cur)? {
                return Ok(stop);
            }
        }
    }

    /// One instruction, with its fuel, its count and its trace: the
    /// body of `exec`, and what compiled code hands back to.
    #[inline]
    fn one<'t>(
        &mut self,
        trees: &'t [Option<BTree<'t>>],
        cur: &mut [Cur<'t>],
    ) -> Result<Option<Stop>, VmError> {
        // Past the last instruction is the same as halt (spec 11.1).
        let Some(&ins) = self.p.code.get(self.pc) else {
            return Ok(Some(Stop::Halt));
        };
        let at = self.pc;
        if let Some(fuel) = &mut self.fuel {
            self.stats.checks += 1;
            self.stats.fuel_checks += 1;
            if *fuel == 0 {
                let msg = format!(
                    "the run used up its fuel of {} instructions",
                    self.budget
                );
                let f = Fault {
                    code: Some("54000"),
                    msg,
                };
                return Err(self.error(Some(at), f));
            }
            *fuel -= 1;
        }
        self.pc += 1;
        self.stats.steps += 1;
        if let Some(p) = &mut self.profile {
            p[at] += 1;
        }
        let r = self.step(ins, trees, cur);
        if self.trace {
            self.trace_line(at, &ins);
        }
        r.map_err(|f| self.error(Some(at), f))
    }

    /// Chapter 23: the compiled code, from the program's module (made
    /// now if this is its first run to get here); false if there is
    /// none, and then the run stays in the interpreter.
    fn tier_up(&mut self) -> bool {
        if self.jit.code.is_some() {
            return !self.trace && self.profile.is_none();
        }
        self.jit.at = u64::MAX;
        let Some(t) = self.jit.tier else {
            return false;
        };
        if self.checked || self.trace || self.profile.is_some() {
            return false;
        }
        let p = self.p;
        let plan = Arc::new(Plan::new(p));
        let after =
            self.jit.counter.steps.load(Ordering::Relaxed) + self.stats.steps;
        let Some(module) = self.jit.counter.module(t.engine, p, &plan, after)
        else {
            return false;
        };
        match module.instance(p) {
            Ok(code) => {
                self.jit.code = Some((code, plan));
                self.jit.at = 0;
                true
            }
            Err(e) => {
                if jit::trace() {
                    eprintln!("jit: {}: no instance: {e}", p.name);
                }
                false
            }
        }
    }

    /// Chapter 23: the run in compiled code, until an instruction needs
    /// the pager (as `exec`). The word registers move into compiled
    /// code's memory and back out at the end.
    fn exec_compiled<'t>(
        &mut self,
        trees: &'t [Option<BTree<'t>>],
        cur: &mut [Cur<'t>],
    ) -> Result<Stop, VmError> {
        let (mut code, plan) = self.jit.code.take().expect("tier_up made it");
        {
            let mem = code.slots();
            for &r in &plan.words {
                jit::put(mem, r, &self.regs[r]);
            }
        }
        let n = self.p.code.len();
        let r = loop {
            let pc = self.pc;
            if pc < n && plan.leader[pc] && plan.compiled[pc] {
                self.enter(&mut *code, &plan, pc);
            }
            if self.pc >= n {
                break Ok(Stop::Halt);
            }
            // Handed back: one instruction in the interpreter, with the
            // word registers it names copied across both ways.
            let touches = &plan.touches[self.pc];
            {
                let mem = code.slots();
                for &r in touches {
                    self.regs[r] = jit::get(mem, r, self.p.regs[r].ty);
                }
            }
            let r = self.one(trees, cur);
            {
                let mem = code.slots();
                for &r in touches {
                    jit::put(mem, r, &self.regs[r]);
                }
            }
            match r {
                Ok(None) => {}
                Ok(Some(stop)) => break Ok(stop),
                Err(e) => break Err(e),
            }
        };
        {
            let mem = code.slots();
            for &r in &plan.words {
                self.regs[r] = jit::get(mem, r, self.p.regs[r].ty);
            }
        }
        self.jit.code = Some((code, plan));
        r
    }

    /// One entry into compiled code at block `pc`: the fuel and the
    /// counts go in through the header and come back out, less the
    /// instructions it charged and did not run.
    fn enter(&mut self, code: &mut dyn Code, plan: &Plan, pc: usize) {
        let given = self
            .fuel
            .map_or(i64::MAX, |f| f.min(i64::MAX as u64) as i64);
        {
            let mem = code.slots();
            jit::write_u64(mem, jit::FUEL, given as u64);
            jit::write_u64(mem, jit::STEPS, 0);
            jit::write_u64(mem, jit::BLOCKS, 0);
        }
        let exit = code.enter(pc).unwrap_or_else(|e| {
            panic!("compiled code of {} failed at {pc}: {e}", self.p.name)
        });
        let mem = code.slots();
        let refund = plan.refund(exit);
        let left = jit::read_u64(mem, jit::FUEL) as i64 + refund as i64;
        let steps = jit::read_u64(mem, jit::STEPS) - refund;
        let blocks = jit::read_u64(mem, jit::BLOCKS);
        self.stats.steps += steps;
        self.stats.compiled += steps;
        self.stats.entries += 1;
        if let Some(f) = &mut self.fuel {
            *f -= (given - left) as u64;
            self.stats.checks += blocks;
            self.stats.fuel_checks += blocks;
        }
        self.pc = exit;
    }

    /// One instruction (spec 8). Returns a `Stop` for the four that
    /// `drive` finishes.
    fn step<'t>(
        &mut self,
        ins: Instr,
        trees: &'t [Option<BTree<'t>>],
        cur: &mut [Cur<'t>],
    ) -> Result<Option<Stop>, Fault> {
        let [a, b, c] = ins.a.map(|x| x as usize);
        // The tree of the cursor operand, for the cursor instructions.
        let tree = |n: usize| trees.get(n).and_then(Option::as_ref);
        // A verified program cannot misuse a temp cursor (spec 10), and
        // `rule` is false for it: skip the search of OPS that
        // `temp_misuse` makes, before every instruction.
        if self.checked
            && let Some(c) = temp_misuse(self.p, &ins)
            && self.rule()
        {
            return Err(not_for_temp(self.p, &ins, c));
        }
        match ins.op {
            Op::Nop => {}
            Op::Halt => return Ok(Some(Stop::Halt)),
            Op::Jump => self.pc = a,
            Op::JumpIf => {
                if matches!(self.regs[a], Value::Bool(true)) {
                    self.pc = b;
                }
            }
            // NULL is not true: a filter skips the row (spec 8.2.1).
            Op::JumpIfNot => {
                if !matches!(self.regs[a], Value::Bool(true)) {
                    self.pc = b;
                }
            }
            Op::JumpIfNull => {
                if matches!(self.regs[a], Value::Null) {
                    self.pc = b;
                }
            }
            // spec 8.2.1: count down; jump while the counter was above 0.
            Op::Loop => {
                if let Value::Int(n) = self.regs[a]
                    && n > 0
                {
                    self.set(a, Value::Int(n - 1))?;
                    self.pc = b;
                }
            }
            Op::Load => self.set(a, self.p.consts[b].clone())?,
            Op::Move => self.set(a, self.regs[b].clone())?,
            Op::Cast => {
                let v = eval::cast(&self.regs[b], self.p.regs[a].ty)?;
                self.set(a, v)?;
            }
            Op::And | Op::Or => {
                let v = eval::logic(ins.op, &self.regs[b], &self.regs[c])?;
                self.set(a, v)?;
            }
            Op::Not => self.set(a, eval::not(&self.regs[b])?)?,
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let v = eval::compare(ins.op, &self.regs[b], &self.regs[c]);
                self.set(a, v)?;
            }
            Op::IsDistinct => {
                let v = eval::is_distinct(&self.regs[b], &self.regs[c]);
                self.set(a, v)?;
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => {
                let v = eval::arith(ins.op, &self.regs[b], &self.regs[c])?;
                self.set(a, v)?;
            }
            Op::Neg => self.set(a, eval::neg(&self.regs[b])?)?,
            Op::Length => self.set(a, eval::length(&self.regs[b])?)?,
            Op::LowerAscii => self.set(a, eval::lower_ascii(&self.regs[b])?)?,
            // The host is asked once per run; every later `now` gives
            // the same moment, as PostgreSQL's now() does in a
            // transaction (spec 13.2.1).
            Op::Now => {
                let t = *self.now.get_or_insert_with(|| self.host.now());
                self.set(a, Value::Timestamp(t))?;
            }
            Op::Random => {
                let s = self.rng.get_or_insert_with(|| self.host.seed());
                let x = splitmix64(s) as i64;
                self.set(a, Value::Int(x))?;
            }
            Op::MakeKey => {
                let k = key::encode(&self.regs[b..b + c]);
                if k.len() > MAX_KEY_LEN {
                    return Err(too_long("key", k.len(), MAX_KEY_LEN));
                }
                self.set(a, Value::Bytes(k))?;
            }
            Op::MakeRow => {
                let r = row::encode(&self.regs[b..b + c]);
                if r.len() > MAX_VALUE_LEN {
                    return Err(too_long("row", r.len(), MAX_VALUE_LEN));
                }
                self.set(a, Value::Bytes(r))?;
            }
            Op::Column | Op::KeyColumn => {
                let v = column(ins.op, &self.regs[b], c)?;
                // The type of stored data: no verifier can know it.
                self.set_data(a, v)?;
            }
            Op::Open if self.p.cursors[a].mode.is_temp() => {
                if self.rule() && self.txn.is_none() {
                    return Err(no_txn());
                }
                self.retire(a);
                // One budget for both (spec 13.2.4): PostgreSQL's
                // work_mem also bounds its sorts and its hash tables.
                let budget = self.host.sort_memory();
                let d = &self.p.cursors[a];
                self.temps[a] = Some(match d.mode {
                    Mode::Hash => Temp::Hash(HashTable::new(budget)),
                    // Chapter 23: the registers each group keeps, and
                    // the n of a top-N sorter.
                    Mode::Group => {
                        let run = parse_run(&d.keyspace, self.p.regs.len())
                            .map_err(|m| fault("42P13", m))?;
                        Temp::Group(Groups::new(run))
                    }
                    _ => match top_of(&d.keyspace) {
                        Some(n) => Temp::Sort(Sorter::top(budget, n)),
                        None => Temp::Sort(Sorter::new(budget)),
                    },
                });
                cur[a] = Cur::Temp;
            }
            // Chapter 19: a column cursor, on a column copy only.
            Op::Open if self.p.cursors[a].mode == Mode::Columns => {
                if self.rule() && self.txn.is_none() {
                    return Err(no_txn());
                }
                let ks = &self.p.cursors[a].keyspace;
                match (self.roots[a], tree(a)) {
                    (Root::Missing, _) => {
                        return Err(fault(
                            "42P01",
                            format!("keyspace \"{ks}\" does not exist"),
                        ));
                    }
                    (Root::Columns(_), Some(_)) => {}
                    _ => {
                        return Err(fault(
                            "42809",
                            format!("keyspace \"{ks}\" is not a column copy"),
                        ));
                    }
                }
                self.temps[a] = Some(Temp::Cols(ColScan::default()));
                cur[a] = Cur::Temp;
            }
            Op::Open => {
                // Chapter 19: rows reach a column copy only through
                // `col_put` and `col_delete`, which keep its groups.
                if self.p.cursors[a].mode == Mode::Write
                    && let Root::Columns(_) = self.roots[a]
                {
                    let ks = &self.p.cursors[a].keyspace;
                    return Err(fault(
                        "42809",
                        format!(
                            "keyspace \"{ks}\" is a column copy: only \
                             col_put and col_delete write it"
                        ),
                    ));
                }
                if self.rule() {
                    let Some(txn) = self.txn else {
                        return Err(no_txn());
                    };
                    let write = self.p.cursors[a].mode == Mode::Write;
                    if write && self.p.cursors[a].keyspace == CATALOG {
                        return Err(system_catalog());
                    }
                    if write && txn == Mode::Read {
                        return Err(fault(
                            "25006",
                            "cannot open a write cursor in a read-only \
                             transaction",
                        ));
                    }
                }
                // Whether the keyspace exists is the data's answer, so
                // this is checked in verified runs too (spec 10.8).
                cur[a] = match (self.roots[a], tree(a)) {
                    (Root::Missing, _) => {
                        let ks = &self.p.cursors[a].keyspace;
                        return Err(fault(
                            "42P01",
                            format!("keyspace \"{ks}\" does not exist"),
                        ));
                    }
                    (_, Some(t)) => Cur::Open(Cursor::new(t)),
                    (_, None) => Cur::Empty,
                };
            }
            Op::Close => {
                self.retire(a);
                cur[a] = Cur::Closed;
            }
            // Spec 8.2.12 (chapter 16): the items of the path in the
            // document. An error (strict mode) jumps to `c`; with `c` the
            // next instruction there is nowhere else to go, so the error
            // is raised instead, as ERROR ON ERROR asks.
            Op::JsonPath => {
                let it = match self.temps[a].take() {
                    Some(Temp::Items(it)) => it,
                    _ => {
                        let text = &self.p.cursors[a].keyspace;
                        let path = Path::parse(text)
                            .map_err(|e| fault(e.code, e.msg))?;
                        Items {
                            path,
                            list: Vec::new(),
                            at: None,
                        }
                    }
                };
                let mut it = it;
                it.list.clear();
                it.at = None;
                cur[a] = Cur::Temp;
                let r = match &self.regs[b] {
                    Value::Null => Ok(()),
                    Value::Json(doc) => match it.path.eval(doc) {
                        Ok(items) => {
                            it.list
                                .extend(items.into_iter().map(<[u8]>::to_vec));
                            Ok(())
                        }
                        Err(e) => Err(fault(e.code, e.msg)),
                    },
                    v => Err(fault(
                        "42804",
                        format!("r{b} should hold json, it holds {v}"),
                    )),
                };
                self.stats.json_items += it.list.len() as u64;
                self.temps[a] = Some(Temp::Items(it));
                if let Err(f) = r {
                    if f.code == Some("42804") || c == self.pc {
                        return Err(f);
                    }
                    self.pc = c;
                }
            }
            Op::JsonScalar => {
                let r = match &self.regs[b] {
                    Value::Null => Ok(Value::Null),
                    Value::Json(item) => json_scalar(item, self.p.regs[a].ty),
                    v => Err(fault(
                        "42804",
                        format!("r{b} should hold json, it holds {v}"),
                    )),
                };
                match r {
                    Ok(v) => self.set(a, v)?,
                    Err(f) if f.code == Some("42804") || c == self.pc => {
                        return Err(f);
                    }
                    Err(_) => {
                        self.set(a, Value::Null)?;
                        self.pc = c;
                    }
                }
            }
            // The cursor's one item; NULL for none. More than one is an
            // error, with `json_path`'s rule for `c`.
            Op::JsonOne => {
                let Some(Temp::Items(it)) = self.temps[b].as_ref() else {
                    return Err(not_for_temp(self.p, &ins, b));
                };
                match it.list.as_slice() {
                    [] => self.set(a, Value::Null)?,
                    [one] => {
                        let v = Value::Json(one.clone());
                        self.set(a, v)?;
                    }
                    _ if c == self.pc => {
                        return Err(fault(
                            "22034",
                            "JSON path expression must return single \
                             item",
                        ));
                    }
                    _ => {
                        self.set(a, Value::Null)?;
                        self.pc = c;
                    }
                }
            }
            Op::JsonWrap => {
                let Some(Temp::Items(it)) = self.temps[b].as_ref() else {
                    return Err(not_for_temp(self.p, &ins, b));
                };
                let v = if c == 1 && it.list.len() == 1 {
                    it.list[0].clone()
                } else {
                    let parts: Vec<&[u8]> =
                        it.list.iter().map(Vec::as_slice).collect();
                    platodb_format::json::array_of(&parts)
                };
                self.set(a, Value::Json(v))?;
            }
            Op::First if matches!(cur[a], Cur::Temp) => {
                let found = match self.temps[a].as_mut() {
                    Some(Temp::Group(g)) => g.first(&mut self.regs),
                    Some(Temp::Cols(cs)) => {
                        let t = tree(a).expect("a column copy's tree");
                        cs.first(t, &mut self.stats)?
                    }
                    Some(Temp::Sort(s)) => s.first(self.host)?,
                    Some(Temp::Items(it)) => {
                        it.at = (!it.list.is_empty()).then_some(0);
                        it.at.is_some()
                    }
                    _ => unreachable!("first on a hash table is refused"),
                };
                if !found {
                    self.pc = b;
                }
            }
            Op::Next if matches!(cur[a], Cur::Temp) => {
                let on = match self.temps[a].as_mut() {
                    Some(Temp::Sort(s)) => {
                        if self.checked && s.current().is_none() {
                            return Err(not_on_key(a));
                        }
                        s.next()?
                    }
                    Some(Temp::Hash(h)) => {
                        if self.checked && h.current().is_none() {
                            return Err(not_on_key(a));
                        }
                        h.next()
                    }
                    Some(Temp::Items(it)) => {
                        let Some(i) = it.at else {
                            return Err(not_on_key(a));
                        };
                        it.at = (i + 1 < it.list.len()).then_some(i + 1);
                        it.at.is_some()
                    }
                    Some(Temp::Cols(cs)) => {
                        let t = tree(a).expect("a column copy's tree");
                        cs.next(t, a, &mut self.stats)?
                    }
                    Some(Temp::Group(g)) => {
                        if self.checked && g.key().is_none() {
                            return Err(not_on_key(a));
                        }
                        g.next(&mut self.regs)
                    }
                    None => unreachable!("an open temp cursor"),
                };
                if on {
                    self.pc = b;
                }
            }
            Op::Value if matches!(self.temps[b], Some(Temp::Items(_))) => {
                let Some(Temp::Items(it)) = self.temps[b].as_ref() else {
                    unreachable!("matched above");
                };
                let Some(i) = it.at else {
                    return Err(not_on_key(b));
                };
                let v = Value::Json(it.list[i].clone());
                self.set(a, v)?;
            }
            // Chapter 23: a group's key.
            Op::Key if matches!(self.temps[b], Some(Temp::Group(_))) => {
                let Some(Temp::Group(g)) = self.temps[b].as_ref() else {
                    unreachable!("matched above");
                };
                let Some(k) = g.key() else {
                    return Err(not_on_key(b));
                };
                let v = Value::Bytes(k.to_vec());
                self.set(a, v)?;
            }
            // Spec 2.3.5 (chapter 23): the group of key r`b` becomes the
            // current one; jump to `c` if it was there before.
            Op::Group => {
                self.cursor(open(cur, a))?;
                self.bytes(b, "a key")?;
                let Some(Temp::Group(g)) = self.temps[a].as_mut() else {
                    unreachable!("group on a group table only");
                };
                let Value::Bytes(k) = &self.regs[b] else {
                    panic!("verifier bug: r{b} holds no key");
                };
                let k = k.clone();
                if g.group(&k, &mut self.regs)? {
                    self.pc = c;
                }
            }
            Op::Key | Op::Value if matches!(cur[b], Cur::Temp) => {
                let pair = match self.temps[b].as_ref() {
                    Some(Temp::Sort(s)) => s.current(),
                    Some(Temp::Hash(h)) => h.current(),
                    Some(Temp::Items(_) | Temp::Cols(_) | Temp::Group(_)) => {
                        unreachable!("refused above")
                    }
                    None => unreachable!("an open temp cursor"),
                };
                let Some((k, v)) = pair else {
                    return Err(not_on_key(b));
                };
                let x = if ins.op == Op::Key { k } else { v };
                self.set(a, Value::Bytes(x.to_vec()))?;
            }
            Op::Put if matches!(cur[a], Cur::Temp) => {
                self.bytes(b, "a key")?;
                self.bytes(c, "a row")?;
                let (k, v) = (self.get_bytes(b).to_vec(), self.get_bytes(c));
                let v = v.to_vec();
                match self.temps[a].as_mut() {
                    Some(Temp::Sort(s)) => s.put(&k, &v, self.host)?,
                    Some(Temp::Hash(h)) => h.put(&k, &v, self.host)?,
                    _ => unreachable!("an open sorter or hash table"),
                }
            }
            // Chapter 15: the probe of a hash join, and its next batch.
            Op::SeekEq if matches!(cur[a], Cur::Temp) => {
                self.bytes(b, "a key")?;
                let k = self.get_bytes(b).to_vec();
                let Some(Temp::Hash(h)) = self.temps[a].as_mut() else {
                    unreachable!("seek_eq on a sorter is refused above");
                };
                if !h.seek(&k)? {
                    self.pc = c;
                }
            }
            Op::NextBatch => {
                let on = match (self.cursor(open(cur, a))?, &mut self.temps[a])
                {
                    (Cur::Temp, Some(Temp::Hash(h))) => {
                        h.next_batch(self.host)?
                    }
                    _ => unreachable!("next_batch on a hash table only"),
                };
                if on {
                    self.pc = b;
                }
            }
            // Spec 9.2 (chapter 14): the first intrinsic. Its reference
            // program is `value`, `column`, `jump_if_null`, `seek_eq`
            // (`intrinsic.rs`); this is the same in one dispatch.
            Op::IndexSeek => {
                let v = self.cursor(on_key(cur, b))?.value_if_present()?;
                let k = match v {
                    None => Value::Null,
                    Some(row) => column(Op::Column, &Value::Bytes(row), 0)?,
                };
                let k = match k {
                    Value::Null => {
                        self.pc = c;
                        return Ok(None);
                    }
                    Value::Bytes(k) => k,
                    v => {
                        return Err(fault(
                            "42804",
                            format!(
                                "index_seek reads a key, the index holds {}",
                                v.type_name()
                            ),
                        ));
                    }
                };
                let on = match (self.cursor(open(cur, a))?, tree(a)) {
                    (Cur::Open(cs), Some(t)) => {
                        cs.seek(&k, Seek::Ge)?;
                        let on = cs.valid() && cs.key() == k.as_slice();
                        if !on {
                            *cs = Cursor::new(t);
                        }
                        on
                    }
                    _ => false,
                };
                if !on {
                    self.pc = c;
                }
            }
            // Spec 9.3 (chapter 17): the second intrinsic. Its reference
            // program opens the sorter and walks the keys under the
            // vertex's prefix, putting each pair (`intrinsic.rs`); this
            // is the same loop in Rust. Fuel pays for every edge, so a
            // walk over a dense graph cannot hide its work in one step.
            Op::Expand => {
                if self.rule() && self.txn.is_none() {
                    return Err(no_txn());
                }
                self.cursor(open(cur, b))?;
                self.retire(a);
                let budget = self.host.sort_memory();
                let mut sorter = Sorter::new(budget);
                let prefix = key::encode(&self.regs[c..c + 1]);
                if prefix.len() > MAX_KEY_LEN {
                    return Err(too_long("key", prefix.len(), MAX_KEY_LEN));
                }
                let mut n = 0u64;
                if let (Cur::Open(cs), Some(t)) = (&mut cur[b], tree(b)) {
                    cs.seek(&prefix, Seek::Ge)?;
                    if !cs.valid() {
                        *cs = Cursor::new(t);
                    }
                    while cs.valid() && cs.key().starts_with(&prefix) {
                        let k = cs.key().to_vec();
                        let v = cs.value()?;
                        sorter.put(&k, &v, self.host)?;
                        n += 1;
                        cs.next()?;
                    }
                }
                self.temps[a] = Some(Temp::Sort(sorter));
                cur[a] = Cur::Temp;
                self.stats.edges += n;
                if let Some(fuel) = &mut self.fuel {
                    if *fuel < n {
                        return Err(fault(
                            "54000",
                            format!(
                                "the run used up its fuel of {} \
                                 instructions",
                                self.budget
                            ),
                        ));
                    }
                    *fuel -= n;
                }
            }
            // Chapter 19: the column instructions (spec 8.2.15).
            Op::RowFirst
            | Op::RowNext
            | Op::Col
            | Op::SelEq
            | Op::SelLt
            | Op::SelLe
            | Op::SelGt
            | Op::SelGe
            | Op::SelCount
            | Op::ColCount
            | Op::ColSum
            | Op::ColMin
            | Op::ColMax
            | Op::ColPut
            | Op::ColDelete => return self.column_op(ins, trees, cur),
            Op::Fail => {
                let (Value::Text(code), Value::Text(msg)) =
                    (&self.p.consts[a], &self.p.consts[b])
                else {
                    return Err(fault(
                        "42804",
                        "fail takes two text constants",
                    ));
                };
                let code = fail_code(code).ok_or_else(|| {
                    fault("42P13", format!("fail cannot raise '{code}'"))
                })?;
                return Err(fault(code, msg.clone()));
            }
            Op::StartsWith | Op::Concat | Op::Like => {
                let (x, y) = (&self.regs[b], &self.regs[c]);
                let v = match ins.op {
                    Op::StartsWith => eval::starts_with(x, y)?,
                    Op::Concat => eval::concat(x, y)?,
                    _ => eval::like(x, y)?,
                };
                self.set(a, v)?;
            }
            Op::DescKey => self.set(a, eval::desc_key(&self.regs[b])?)?,
            Op::First | Op::Last => {
                let on = match self.cursor(open(cur, a))? {
                    Cur::Open(cs) if ins.op == Op::First => {
                        cs.first()?;
                        cs.valid()
                    }
                    Cur::Open(cs) => {
                        cs.last()?;
                        cs.valid()
                    }
                    _ => false,
                };
                if !on {
                    self.pc = b;
                }
            }
            Op::SeekGe | Op::SeekLe | Op::SeekEq => {
                self.bytes(b, "a key")?;
                let cs = self.cursor(open(cur, a))?;
                let k = self.get_bytes(b);
                let on = match (cs, tree(a)) {
                    (Cur::Open(cs), Some(t)) => {
                        let how = match ins.op {
                            Op::SeekLe => Seek::Le,
                            _ => Seek::Ge,
                        };
                        cs.seek(k, how)?;
                        let on = cs.valid()
                            && (ins.op != Op::SeekEq || cs.key() == k);
                        if !on {
                            // A failed seek leaves the cursor on no key.
                            *cs = Cursor::new(t);
                        }
                        on
                    }
                    _ => false,
                };
                if !on {
                    self.pc = c;
                }
            }
            Op::Next | Op::Prev => {
                let cs = self.cursor(on_key(cur, a))?;
                if ins.op == Op::Next {
                    cs.next()?;
                } else {
                    cs.prev()?;
                }
                if cs.valid() {
                    self.pc = b;
                }
            }
            Op::Key => {
                let k = self.cursor(on_key(cur, b))?.key().to_vec();
                self.set(a, Value::Bytes(k))?;
            }
            // NULL if a write deleted the key the cursor is on (2.3).
            Op::Value => {
                let v = self.cursor(on_key(cur, b))?.value_if_present()?;
                self.set(a, v.map_or(Value::Null, Value::Bytes))?;
            }
            Op::Put | Op::Insert | Op::Delete => {
                if self.rule() && self.p.cursors[a].mode != Mode::Write {
                    return Err(fault(
                        "25006",
                        format!("cannot write through read cursor c{a}"),
                    ));
                }
                self.cursor(open(cur, a))?;
                // An open write cursor means a write transaction, and
                // `begin write` made sure the tree exists.
                let t = tree(a).expect("write transactions have a tree");
                let ks = &self.p.cursors[a].keyspace;
                let before = self.stats.changes;
                self.write(ins.op, t, ks, b, c)?;
                let first =
                    self.p.cursors.iter().position(|c| c.mode == Mode::Write);
                if first == Some(a) {
                    self.stats.written += self.stats.changes - before;
                }
            }
            Op::Begin => {
                if self.rule() && self.txn.is_some() {
                    return Err(fault(
                        "25001",
                        "there is already a transaction in progress",
                    ));
                }
                let mode = if a == 1 { Mode::Write } else { Mode::Read };
                return Ok(Some(Stop::Begin(mode)));
            }
            Op::Commit | Op::Rollback => {
                if self.rule() && self.txn.is_none() {
                    return Err(no_txn());
                }
                return Ok(Some(if ins.op == Op::Commit {
                    Stop::Commit
                } else {
                    Stop::Rollback
                }));
            }
            // The row goes to the caller now, and the run waits there
            // until it is asked for the next one (chapter 13).
            Op::Emit => {
                self.stats.rows += 1;
                return Ok(Some(Stop::Row(a, b)));
            }
        }
        Ok(None)
    }

    /// One column instruction (chapter 19, spec 8.2.15).
    fn column_op<'t>(
        &mut self,
        ins: Instr,
        trees: &'t [Option<BTree<'t>>],
        cur: &mut [Cur<'t>],
    ) -> Result<Option<Stop>, Fault> {
        let [a, b, c] = ins.a.map(|x| x as usize);
        // The cursor operand: second for `col` and the folds.
        let cc = match ins.op {
            Op::Col
            | Op::SelCount
            | Op::ColCount
            | Op::ColSum
            | Op::ColMin
            | Op::ColMax => b,
            _ => a,
        };
        if self.rule() && !matches!(cur[cc], Cur::Temp) {
            return Err(fault("24000", format!("cursor c{cc} is not open")));
        }
        // An open column cursor is on a column copy, which has a tree.
        let t = trees[cc].as_ref().expect("a column copy's tree");
        if matches!(ins.op, Op::ColPut | Op::ColDelete) {
            if self.rule() && self.txn != Some(Mode::Write) {
                return Err(fault(
                    "25006",
                    format!(
                        "{} writes, and the transaction is read-only",
                        ins.op.name()
                    ),
                ));
            }
            self.bytes(b, "a key")?;
            let k = self.get_bytes(b).to_vec();
            if ins.op == Op::ColPut {
                self.bytes(c, "a row")?;
                columns::put_row(t, &k, self.get_bytes(c))?;
            } else {
                columns::delete_row(t, &k)?;
            }
            return Ok(None);
        }
        let Some(Temp::Cols(cs)) = self.temps[cc].as_mut() else {
            unreachable!("an open column cursor holds its scan")
        };
        let stats = &mut self.stats;
        let mut looked = 0;
        match ins.op {
            Op::RowFirst | Op::RowNext => {
                let on = if ins.op == Op::RowFirst {
                    cs.row_first(a)?
                } else {
                    cs.row_next(a)?
                };
                if on {
                    if ins.op == Op::RowNext {
                        self.pc = b;
                    }
                } else if ins.op == Op::RowFirst {
                    self.pc = b;
                }
            }
            Op::Col => {
                let v = cs.value(t, cc, c, stats)?;
                self.set_data(a, v)?;
            }
            op if op.sel_cmp().is_some() => {
                looked = cs.select(t, a, op, b, &self.regs[c], stats)?;
            }
            op => {
                let ty = self.p.regs[a].ty;
                let (v, n) = cs.fold(t, cc, op, c, &self.regs[a], ty, stats)?;
                looked = n;
                self.set_data(a, v)?;
            }
        }
        // Fuel pays for every value, as for `expand`'s edges: a scan of
        // a million rows cannot hide in a thousand instructions.
        if let Some(fuel) = &mut self.fuel {
            if *fuel < looked {
                return Err(fault(
                    "54000",
                    format!(
                        "the run used up its fuel of {} instructions",
                        self.budget
                    ),
                ));
            }
            *fuel -= looked;
        }
        Ok(None)
    }

    fn write(
        &mut self,
        op: Op,
        t: &BTree<'_>,
        keyspace: &str,
        k: usize,
        v: usize,
    ) -> Result<(), Fault> {
        self.bytes(k, "a key")?;
        if op != Op::Delete {
            self.bytes(v, "a row")?;
        }
        let key = self.get_bytes(k);
        let changed = match op {
            Op::Delete => t.delete(key)?,
            _ => {
                let value = self.get_bytes(v);
                if op == Op::Insert && t.get(key)?.is_some() {
                    return Err(fault(
                        "23505",
                        format!(
                            "duplicate key value violates unique \
                             constraint \"{keyspace}\": key {} already exists",
                            show_key(key)
                        ),
                    ));
                }
                t.put(key, value)?;
                true
            }
        };
        if changed {
            self.stats.changes += 1;
        }
        Ok(())
    }

    /// Closes sorter or hash table `c`, if it is one, adding what it
    /// did to the stats; its scratch files go with it.
    fn retire(&mut self, c: usize) {
        match self.temps.get_mut(c).and_then(Option::take) {
            Some(Temp::Group(g)) => {
                self.stats.grouped += g.stats.rows;
                self.stats.group_probes += g.stats.probes;
                self.stats.groups_made += g.stats.groups;
            }
            Some(Temp::Sort(s)) => {
                self.stats.sorted += s.stats.pairs;
                self.stats.sort_dropped += s.stats.dropped;
                self.stats.sort_runs += s.stats.runs;
                self.stats.sort_pages_written += s.stats.pages_written;
                self.stats.sort_pages_read += s.stats.pages_read;
            }
            Some(Temp::Hash(h)) => {
                self.stats.hashed += h.stats.pairs;
                self.stats.hash_batches =
                    self.stats.hash_batches.max(h.stats.batches);
                self.stats.hash_pages_written += h.stats.pages_written;
                self.stats.hash_pages_read += h.stats.pages_read;
            }
            Some(Temp::Items(_) | Temp::Cols(_)) | None => {}
        }
    }

    fn retire_temps(&mut self) {
        for c in 0..self.temps.len() {
            self.retire(c);
        }
    }

    /// One check of a rule the verifier proves (spec 10): made, and
    /// counted, only when the program was not verified.
    fn rule(&mut self) -> bool {
        if self.checked {
            self.stats.checks += 1;
        }
        self.checked
    }

    /// A cursor check: unverified, a broken rule is the program's error;
    /// verified, it cannot happen, and if it does, platodb has a bug.
    /// Safe Rust needs the match to reach the cursor either way.
    fn cursor<T>(&mut self, r: Result<T, Fault>) -> Result<T, Fault> {
        if self.rule() {
            return r;
        }
        Ok(r.unwrap_or_else(|f| panic!("verifier bug: {}", f.msg)))
    }

    /// Writes register `r` with a value whose type the verifier proved.
    fn set(&mut self, r: usize, v: Value) -> Result<(), Fault> {
        if self.checked {
            return self.set_data(r, v);
        }
        debug_assert!(Type::of(&v).is_none_or(|t| t == self.p.regs[r].ty));
        self.store(r, v);
        Ok(())
    }

    /// Writes register `r`, if the value has the register's type: always
    /// checked, for values the data decides (spec 2.2).
    fn set_data(&mut self, r: usize, v: Value) -> Result<(), Fault> {
        self.stats.checks += 1;
        let decl = self.p.regs[r].ty;
        match Type::of(&v) {
            Some(t) if t != decl => Err(fault(
                "42804",
                format!("r{r} is {}, the value is {}", decl.name(), t.name()),
            )),
            _ => {
                self.store(r, v);
                Ok(())
            }
        }
    }

    fn store(&mut self, r: usize, v: Value) {
        // Spec 2.1.4: a register holds only the canonical NaN, whichever
        // NaN the CPU made (x86-64 makes a negative one, arm64 a positive
        // one). -0.0 stays -0.0.
        self.regs[r] = match v {
            Value::Float(f) if f.is_nan() => Value::Float(canonical_float(f)),
            v => v,
        };
    }

    /// The bytes in register `r`, which must hold a key or a row: never
    /// NULL in a verified program (spec 10.4).
    fn bytes(&mut self, r: usize, what: &str) -> Result<(), Fault> {
        if !self.rule() {
            return Ok(());
        }
        match &self.regs[r] {
            Value::Bytes(_) => Ok(()),
            v => Err(fault(
                "42804",
                format!("r{r} should hold {what}, it holds {v}"),
            )),
        }
    }

    fn get_bytes(&self, r: usize) -> &[u8] {
        match &self.regs[r] {
            Value::Bytes(b) => b,
            v => panic!("verifier bug: r{r} holds {v}, not bytes"),
        }
    }

    fn trace_line(&self, at: usize, ins: &Instr) {
        let mut effect = String::new();
        if ins.op.writes_reg() && self.pc == at + 1 {
            let r = ins.a[0] as usize;
            effect = format!("r{r} = {}", self.regs[r]);
        } else if self.pc != at + 1 {
            effect = format!("jump to {}", self.pc);
        }
        let line = format!("vm: {at:>4}  {:<28}{effect}", instr_text(ins));
        eprintln!("{}", line.trim_end());
    }
}

fn park(c: Cur<'_>) -> Slot {
    match c {
        Cur::Closed => Slot::Closed,
        Cur::Empty => Slot::Empty,
        Cur::Temp => Slot::Temp,
        Cur::Open(cs) => Slot::Parked(cs.park()),
    }
}

fn too_long(what: &str, len: usize, max: usize) -> Fault {
    let msg = format!("{what} of {len} bytes is over the limit of {max}");
    fault("54000", msg)
}

/// Spec 10.4: no program writes the catalog; the host does, through
/// the store, so that a root page in it is always a tree's root.
pub(crate) fn system_catalog() -> Fault {
    fault(
        "42501",
        "permission denied: \"catalog\" is a system catalog",
    )
}

/// The SQLSTATEs `fail` may raise (spec 8.2.12): the constraint
/// errors of the SQL front end, LIMIT's and OFFSET's, and the class of
/// a user's own.
pub const FAIL_CODES: &[&str] = &[
    "23502", "23505", "23514", "21000", "2201W", "2201X", "P0001",
];

/// `json_scalar` (spec 8.2.12): a JSON scalar as a value of type `to`,
/// read as its text would be (spec 11.6): a string as its characters,
/// a number as its digits, true and false as those words, and `null`
/// as NULL. So `"42"` and `42` both give the int 42, and 1.5 gives no
/// int at all (22P02), as in PostgreSQL. An array or object is no
/// scalar (2203F).
pub(crate) fn json_scalar(item: &[u8], to: Type) -> Result<Value, Fault> {
    use platodb_format::json::{self, Node};
    let text = match json::node(item)
        .map_err(|e| fault("XX001", format!("json: {e}")))?
    {
        Node::Null => return Ok(Value::Null),
        Node::Bool(b) => b.to_string(),
        Node::Int(i) => i.to_string(),
        Node::Float(f) => json::float_text(f),
        Node::Str(s) => s.to_string(),
        Node::Array(_) | Node::Object(_) => {
            return Err(fault(
                "2203F",
                "JSON path expression in JSON_VALUE must return single \
                 scalar item",
            ));
        }
    };
    crate::input::parse(&text, to).map_err(|(code, msg)| fault(code, msg))
}

pub(crate) fn fail_code(code: &str) -> Option<&'static str> {
    FAIL_CODES.iter().find(|c| **c == code).copied()
}

/// The sorter or hash table an instruction uses in a way it does not
/// allow (spec 2.3.1, 2.3.2), or the table cursor given to `next_batch`.
/// A sorter is filled with `put` and read with `first`, `next`, `key`
/// and `value`; a hash table is filled with `put` and read with
/// `seek_eq`, `next`, `key`, `value` and `next_batch`.
pub(crate) fn temp_misuse(p: &Program, ins: &Instr) -> Option<usize> {
    let mode = |c: u32| p.cursors.get(c as usize).map(|d| d.mode);
    let temp = |c: u32| mode(c).is_some_and(Mode::is_temp);
    let items = |c: u32| mode(c) == Some(Mode::Items);
    let group = |c: u32| mode(c) == Some(Mode::Group);
    // Chapter 19: a column cursor takes `open`, `close`, `first`, `next`
    // and the column instructions; those take nothing else.
    let mut slot = 0;
    for arg in ins.op.args() {
        if *arg == Arg::Cur {
            let c = ins.a[slot];
            let cols = mode(c) == Some(Mode::Columns);
            let any =
                matches!(ins.op, Op::Open | Op::Close | Op::First | Op::Next);
            if ins.op.is_column() != cols && !(cols && any) {
                return Some(c as usize);
            }
        }
        slot += if *arg == Arg::Regs { 2 } else { 1 };
    }
    let [a, b, _] = ins.a;
    // Chapter 23: `group` is a group table's, which also takes `open`,
    // `close`, `first`, `next` and `key`, and nothing else.
    match ins.op {
        Op::Group if !group(a) => return Some(a as usize),
        Op::Open | Op::Close | Op::First | Op::Next | Op::Group => {}
        Op::Key if group(b) => {}
        _ => {
            let mut slot = 0;
            for arg in ins.op.args() {
                if *arg == Arg::Cur && group(ins.a[slot]) {
                    return Some(ins.a[slot] as usize);
                }
                slot += if *arg == Arg::Regs { 2 } else { 1 };
            }
        }
    }
    match ins.op {
        Op::Last
        | Op::Prev
        | Op::SeekGe
        | Op::SeekLe
        | Op::Insert
        | Op::Delete
            if temp(a) =>
        {
            Some(a as usize)
        }
        Op::SeekEq if mode(a) == Some(Mode::Sort) => Some(a as usize),
        Op::First if mode(a) == Some(Mode::Hash) => Some(a as usize),
        Op::NextBatch if mode(a) != Some(Mode::Hash) => Some(a as usize),
        Op::IndexSeek if temp(a) => Some(a as usize),
        Op::IndexSeek if temp(b) => Some(b as usize),
        // Chapter 17: `expand` fills a sorter from a keyspace.
        Op::Expand if mode(a) != Some(Mode::Sort) => Some(a as usize),
        Op::Expand if temp(b) => Some(b as usize),
        // Chapter 16: `json_path` fills an item cursor; `first`, `next`
        // and `value` read it; nothing else touches it.
        Op::Open | Op::Put | Op::SeekEq if items(a) => Some(a as usize),
        Op::Key if items(b) => Some(b as usize),
        Op::JsonPath if !items(a) => Some(a as usize),
        Op::JsonWrap | Op::JsonOne if !items(b) => Some(b as usize),
        _ => None,
    }
}

pub(crate) fn not_for_temp(p: &Program, ins: &Instr, c: usize) -> Fault {
    let cols = p.cursors.get(c).map(|d| d.mode) == Some(Mode::Columns);
    let name = ins.op.name();
    if ins.op.is_column() && !cols {
        return fault(
            "42809",
            format!(
                "c{c} is not a column cursor, and {name} is a column cursor's"
            ),
        );
    }
    if cols {
        return fault(
            "42809",
            format!(
                "c{c} is a column cursor, and {name} is not a column cursor's"
            ),
        );
    }
    let what = match p.cursors.get(c).map(|d| d.mode) {
        _ if ins.op == Op::Group
            && c == ins.a[0] as usize
            && p.cursors.get(c).map(|d| d.mode) != Some(Mode::Group) =>
        {
            return fault(
                "42809",
                format!(
                    "c{c} is not a group table, and group is a group table's"
                ),
            );
        }
        Some(Mode::Group) => "a group table",
        _ if ins.op == Op::Expand && c == ins.a[0] as usize => {
            return fault(
                "42809",
                format!("c{c} is not a sorter, and expand fills a sorter"),
            );
        }
        Some(Mode::Items) => "an item cursor",
        _ if matches!(ins.op, Op::JsonPath | Op::JsonOne | Op::JsonWrap) => {
            return fault(
                "42809",
                format!(
                    "c{c} is not an item cursor, and {} is an item \
                     cursor's",
                    ins.op.name()
                ),
            );
        }
        Some(Mode::Sort) => "a sorter",
        Some(Mode::Hash) => "a hash table",
        _ => {
            return fault(
                "42809",
                format!(
                    "c{c} is not a hash table, and {} is a hash table's",
                    ins.op.name()
                ),
            );
        }
    };
    fault(
        "42809",
        format!("c{c} is {what}, and {} is not {what}'s", ins.op.name()),
    )
}

fn not_on_key(c: usize) -> Fault {
    fault("24000", format!("cursor c{c} is not positioned on a key"))
}

fn no_txn() -> Fault {
    fault("25P01", "there is no transaction in progress")
}

/// Cursor `c`, which must be open.
fn open<'a, 't>(
    cur: &'a mut [Cur<'t>],
    c: usize,
) -> Result<&'a mut Cur<'t>, Fault> {
    match &mut cur[c] {
        Cur::Closed => Err(fault("24000", format!("cursor c{c} is not open"))),
        open => Ok(open),
    }
}

/// Cursor `c`, which must be open and on a key.
fn on_key<'a, 't>(
    cur: &'a mut [Cur<'t>],
    c: usize,
) -> Result<&'a mut Cursor<'t>, Fault> {
    match open(cur, c)? {
        Cur::Open(cs) if cs.valid() => Ok(cs),
        _ => Err(fault(
            "24000",
            format!("cursor c{c} is not positioned on a key"),
        )),
    }
}

/// Column `i` of the row (or, for `key_column`, component `i` of the key)
/// in `src`. A row with fewer columns gives NULL, as in SQLite, where a
/// row written before `ALTER TABLE ADD COLUMN` lacks the new column.
fn column(op: Op, src: &Value, i: usize) -> Result<Value, Fault> {
    let bytes = match src {
        Value::Null => return Ok(Value::Null),
        Value::Bytes(b) => b,
        v => {
            return Err(fault(
                "42804",
                format!("{} reads bytes, not {}", op.name(), v.type_name()),
            ));
        }
    };
    let bad = |e: platodb_format::FormatError| {
        fault("XX001", format!("{}: {e}", op.name()))
    };
    let mut values = if op == Op::Column {
        row::decode(bytes).map_err(bad)?
    } else {
        key::decode(bytes)
            .map_err(bad)?
            .into_iter()
            .map(|(v, _)| v)
            .collect()
    };
    Ok(if i < values.len() {
        values.swap_remove(i)
    } else {
        Value::Null
    })
}

/// A key for an error message: its values if it decodes, else its hex.
fn show_key(k: &[u8]) -> String {
    match key::decode(k) {
        Ok(parts) => {
            let s: Vec<String> =
                parts.iter().map(|(v, _)| v.to_string()).collect();
            format!("({})", s.join(", "))
        }
        Err(_) => format!("x'{}'", key::hex(k)),
    }
}
