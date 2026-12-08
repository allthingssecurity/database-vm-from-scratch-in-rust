//! Chapter 23: what the JIT compiles, and how compiled code and the
//! interpreter share one run (spec 13.6).
//!
//! The machine stays the interpreter. A JIT engine (`platodb-jit`
//! natively, the browser's own engine in `platodb-web`) turns a verified
//! program into a WebAssembly module, and a run that has executed enough
//! instructions switches to it at the next instruction that starts a
//! block. Compiled code does only what is cheap to do without the
//! store: jumps, loads and moves, logic, comparisons and arithmetic on
//! registers that hold one machine word (bool, int, float, timestamp).
//! Every other instruction (cursors, keys and rows, text, `emit`) it
//! hands back: compiled code returns the instruction's index, the
//! interpreter executes that one instruction with its own code, and
//! compiled code goes on at the next block. An instruction that would
//! fail (overflow, division by zero) is handed back too, before it
//! changes anything, so the interpreter raises the error itself, with
//! its own message: the JIT has no error messages of its own.
//!
//! The word registers live in compiled code's memory while it runs, the
//! others stay in the run's registers; an instruction handed back has
//! the word registers it names copied across before and after.
//!
//! Fuel and the count of instructions stay exact. Compiled code charges
//! a whole block when it enters it and checks the fuel once; if the
//! fuel is too low, or the block is left early, the instructions not
//! run are given back, and the interpreter runs them one at a time, so
//! a run that uses up its fuel fails at the same instruction with the
//! same message as an interpreted one.

use crate::op::{Arg, Instr, Op};
use crate::program::{Mode, Program, Type};
use platodb_format::Value;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

/// Bytes before the registers in compiled code's memory: the fuel left
/// (i64), the instructions run and the blocks entered (u64 each).
pub const HEADER: usize = 32;
pub const FUEL: u64 = 0;
pub const STEPS: u64 = 8;
pub const BLOCKS: u64 = 16;
/// Bytes per register: a flag (0 for NULL, 1 for a value, as an i32),
/// then the value in 8 bytes at offset 8.
pub const SLOT: usize = 16;

/// Where register `r`'s slot starts.
pub fn slot(r: usize) -> usize {
    HEADER + SLOT * r
}

/// The registers compiled code keeps: those whose values fit in one
/// 64-bit word.
pub fn word(t: Type) -> bool {
    matches!(t, Type::Bool | Type::Int | Type::Float | Type::Timestamp)
}

/// Does compiled code do instruction `ins` itself? Only for operands of
/// the types written here; anything else is handed back.
pub fn compiles(p: &Program, ins: &Instr) -> bool {
    let [a, b, c] = ins.a.map(|x| x as usize);
    let ty = |r: usize| p.regs[r].ty;
    let w = |r: usize| word(ty(r));
    let num = |t: Type| matches!(t, Type::Int | Type::Float);
    match ins.op {
        Op::Nop | Op::Jump => true,
        Op::JumpIf | Op::JumpIfNot | Op::JumpIfNull | Op::Loop => w(a),
        Op::Load => {
            w(a) && matches!(
                p.consts[b],
                Value::Null
                    | Value::Bool(_)
                    | Value::Int(_)
                    | Value::Float(_)
                    | Value::Timestamp(_)
            )
        }
        Op::Move => w(a) && w(b),
        Op::And | Op::Or | Op::Not => true,
        Op::Eq
        | Op::Ne
        | Op::Lt
        | Op::Le
        | Op::Gt
        | Op::Ge
        | Op::IsDistinct => w(b) && ty(b) == ty(c),
        Op::Add | Op::Sub | Op::Mul | Op::Div => num(ty(b)) && ty(b) == ty(c),
        Op::Rem => ty(b) == Type::Int && ty(c) == Type::Int,
        Op::Neg => num(ty(b)),
        Op::Cast => {
            (ty(a) == ty(b) && w(a))
                || matches!(
                    (ty(b), ty(a)),
                    (Type::Int, Type::Float) | (Type::Float, Type::Int)
                )
        }
        _ => false,
    }
}

/// What the JIT does with a program: which instructions compiled code
/// runs, and where its blocks start and end.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Per instruction: run by compiled code (else handed back).
    pub compiled: Vec<bool>,
    /// Per instruction: the start of a block, where compiled code may
    /// be entered. Every instruction handed back starts a block of its
    /// own, as does every jump target and every instruction after a
    /// jump or after one handed back.
    pub leader: Vec<bool>,
    /// Per instruction: where its block ends (the next leader).
    pub end: Vec<usize>,
    /// Per instruction: the word registers it names, which are copied
    /// between compiled code's memory and the run when it is handed
    /// back (a group table's registers included, for `group`, `first`
    /// and `next` on one).
    pub touches: Vec<Vec<usize>>,
    /// The word registers.
    pub words: Vec<usize>,
}

impl Plan {
    pub fn new(p: &Program) -> Plan {
        let n = p.code.len();
        let compiled: Vec<bool> =
            p.code.iter().map(|ins| compiles(p, ins)).collect();
        let mut leader = vec![false; n + 1];
        leader[0] = true;
        for (i, ins) in p.code.iter().enumerate() {
            let mut slot = 0;
            let mut jumps = matches!(ins.op, Op::Halt | Op::Fail);
            for arg in ins.op.args() {
                if *arg == Arg::Label {
                    leader[ins.a[slot] as usize] = true;
                    jumps = true;
                }
                slot += if *arg == Arg::Regs { 2 } else { 1 };
            }
            if jumps || !compiled[i] {
                leader[i + 1] = true;
            }
            if !compiled[i] {
                leader[i] = true;
            }
        }
        let mut end = vec![n; n];
        let mut next = n;
        for i in (0..n).rev() {
            end[i] = next;
            if leader[i] {
                next = i;
            }
        }
        leader.truncate(n);
        let words: Vec<usize> =
            (0..p.regs.len()).filter(|&r| word(p.regs[r].ty)).collect();
        let touches = p.code.iter().map(|ins| touched(p, ins)).collect();
        Plan {
            compiled,
            leader,
            end,
            touches,
            words,
        }
    }

    /// Instructions of a block that compiled code charged and did not
    /// run, when it hands back instruction `pc` (0 for an instruction
    /// that is not compiled: it was never charged).
    pub fn refund(&self, pc: usize) -> u64 {
        match self.compiled.get(pc) {
            Some(true) => (self.end[pc] - pc) as u64,
            _ => 0,
        }
    }

    /// The blocks of compiled instructions.
    pub fn blocks(&self) -> usize {
        (0..self.compiled.len())
            .filter(|&i| self.leader[i] && self.compiled[i])
            .count()
    }

    pub fn count_compiled(&self) -> usize {
        self.compiled.iter().filter(|c| **c).count()
    }
}

/// The word registers an instruction reads or writes.
fn touched(p: &Program, ins: &Instr) -> Vec<usize> {
    let mut regs = Vec::new();
    let mut slot = 0;
    for arg in ins.op.args() {
        match arg {
            Arg::Reg => regs.push(ins.a[slot] as usize),
            Arg::Regs => {
                let (first, count) = (ins.a[slot], ins.a[slot + 1]);
                regs.extend((first..first + count).map(|r| r as usize));
            }
            Arg::Cur => {
                let d = &p.cursors[ins.a[slot] as usize];
                if d.mode == Mode::Group
                    && matches!(ins.op, Op::Group | Op::First | Op::Next)
                {
                    let run =
                        crate::group::parse_run(&d.keyspace, p.regs.len())
                            .unwrap_or_default();
                    regs.extend(run);
                }
            }
            _ => {}
        }
        slot += if *arg == Arg::Regs { 2 } else { 1 };
    }
    regs.retain(|&r| word(p.regs[r].ty));
    regs.sort_unstable();
    regs.dedup();
    regs
}

/// A register's value into its slot.
pub fn put(mem: &mut [u8], r: usize, v: &Value) {
    let (flag, bits) = match v {
        Value::Null => (0u32, 0u64),
        Value::Bool(b) => (1, u64::from(*b)),
        Value::Int(i) | Value::Timestamp(i) => (1, *i as u64),
        Value::Float(f) => (1, f.to_bits()),
        v => panic!("r{r} is a word register and holds {v}"),
    };
    let s = slot(r);
    mem[s..s + 4].copy_from_slice(&flag.to_le_bytes());
    mem[s + 8..s + 16].copy_from_slice(&bits.to_le_bytes());
}

/// A register's value from its slot, as a value of type `t`.
pub fn get(mem: &[u8], r: usize, t: Type) -> Value {
    let s = slot(r);
    let flag = u32::from_le_bytes(mem[s..s + 4].try_into().expect("4 bytes"));
    let bits = u64::from_le_bytes(mem[s + 8..s + 16].try_into().expect("8"));
    if flag == 0 {
        return Value::Null;
    }
    match t {
        Type::Bool => Value::Bool(bits != 0),
        Type::Int => Value::Int(bits as i64),
        Type::Timestamp => Value::Timestamp(bits as i64),
        Type::Float => Value::Float(f64::from_bits(bits)),
        t => panic!("r{r} is {}, not a word register", t.name()),
    }
}

pub fn read_u64(mem: &[u8], at: u64) -> u64 {
    let at = at as usize;
    u64::from_le_bytes(mem[at..at + 8].try_into().expect("8 bytes"))
}

pub fn write_u64(mem: &mut [u8], at: u64, v: u64) {
    let at = at as usize;
    mem[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// A JIT engine: compiles a program for this machine or this browser.
pub trait Engine: Send + Sync {
    fn name(&self) -> &'static str;
    fn compile(
        &self,
        p: &Program,
        plan: &Plan,
    ) -> Result<Arc<dyn Module>, String>;
}

/// A compiled program, kept between runs by its prepared statement.
pub trait Module: Send + Sync {
    /// Compiled code for one run, with its own memory.
    fn instance(&self, p: &Program) -> Result<Box<dyn Code>, String>;
    /// The WebAssembly module's size, and its instructions.
    fn wasm_bytes(&self) -> usize;
    fn wasm_ops(&self) -> usize;
}

/// Compiled code of one run.
pub trait Code: Send {
    /// Runs from block `pc` until an instruction must be handed back;
    /// returns its index (the program's length if the run fell off its
    /// end). An error is a trap of the engine: a bug in the JIT.
    fn enter(&mut self, pc: usize) -> Result<usize, String>;
    /// The header and the slots, in compiled code's memory.
    fn slots(&mut self) -> &mut [u8];
}

/// When to compile: the engine, and after how many instructions of a
/// program (over all its runs) the next run switches to compiled code.
#[derive(Clone, Copy)]
pub struct Tier {
    pub engine: &'static dyn Engine,
    pub after: u64,
}

static TIER: RwLock<Option<Tier>> = RwLock::new(None);
static TRACE: AtomicBool = AtomicBool::new(false);
static COMPILED: AtomicU64 = AtomicU64::new(0);

/// The tier every run starts with: None (the default) interprets only.
pub fn set_tier(t: Option<Tier>) {
    *TIER.write().unwrap_or_else(|e| e.into_inner()) = t;
}

pub fn tier() -> Option<Tier> {
    *TIER.read().unwrap_or_else(|e| e.into_inner())
}

/// PLATODB_TRACE=jit: a line on standard error for each compilation.
pub fn set_trace(on: bool) {
    TRACE.store(on, Ordering::Relaxed);
}

pub fn trace() -> bool {
    TRACE.load(Ordering::Relaxed)
}

static RUN_STEPS: AtomicU64 = AtomicU64::new(0);
static COMPILED_STEPS: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);

/// Programs compiled in this process so far.
pub fn compilations() -> u64 {
    COMPILED.load(Ordering::Relaxed)
}

/// What every run of this process did so far: (programs compiled,
/// instructions run, of them by compiled code, entries into it).
pub fn totals() -> (u64, u64, u64, u64) {
    (
        COMPILED.load(Ordering::Relaxed),
        RUN_STEPS.load(Ordering::Relaxed),
        COMPILED_STEPS.load(Ordering::Relaxed),
        ENTRIES.load(Ordering::Relaxed),
    )
}

/// A run's counts, added to the totals when it ends.
pub(crate) fn count_run(steps: u64, compiled: u64, entries: u64) {
    RUN_STEPS.fetch_add(steps, Ordering::Relaxed);
    COMPILED_STEPS.fetch_add(compiled, Ordering::Relaxed);
    ENTRIES.fetch_add(entries, Ordering::Relaxed);
}

/// What a prepared statement keeps for the JIT: the instructions its
/// runs executed so far, and its module once compiled (None if the
/// engine refused it; then it is never tried again).
#[derive(Default)]
pub struct Counter {
    pub(crate) steps: AtomicU64,
    module: OnceLock<Option<Arc<dyn Module>>>,
}

impl fmt::Debug for Counter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let compiled = matches!(self.module.get(), Some(Some(_)));
        write!(f, "Counter({:?}, {compiled})", self.steps)
    }
}

impl Counter {
    /// Compiled already: a new run starts in compiled code.
    pub(crate) fn ready(&self) -> bool {
        self.module.get().is_some()
    }

    /// The module, compiled at the first call.
    pub(crate) fn module(
        &self,
        engine: &dyn Engine,
        p: &Program,
        plan: &Plan,
        after: u64,
    ) -> Option<Arc<dyn Module>> {
        self.module
            .get_or_init(|| match engine.compile(p, plan) {
                Ok(m) => {
                    COMPILED.fetch_add(1, Ordering::Relaxed);
                    if trace() {
                        eprintln!(
                            "jit: compiled {} after {} instructions: {} of \
                             {} instructions in {} blocks, {} bytes of \
                             WebAssembly ({} instructions), {}",
                            p.name,
                            after,
                            plan.count_compiled(),
                            p.code.len(),
                            plan.blocks(),
                            m.wasm_bytes(),
                            m.wasm_ops(),
                            engine.name()
                        );
                    }
                    Some(m)
                }
                Err(e) => {
                    if trace() {
                        eprintln!("jit: {} not compiled: {e}", p.name);
                    }
                    None
                }
            })
            .clone()
    }
}
