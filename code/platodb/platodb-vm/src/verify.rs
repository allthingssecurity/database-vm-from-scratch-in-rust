//! The verifier (spec 10): before a program runs, prove that no run of
//! it breaks a rule that does not depend on the data, whatever its
//! arguments and whatever the database holds. A program the verifier
//! accepts never fails with a wrong type in a register, a cursor that
//! is closed or on no key, a NULL key, or a transaction in the wrong
//! state; and every loop in it either counts down or steps a cursor.
//!
//! Three passes, all over the code as the loader left it:
//!
//! 1. Types, one instruction at a time (10.3). A register's type is
//!    declared, so no flow is needed: the verifier runs the interpreter's
//!    own `eval` functions on one value of each declared type.
//! 2. Loops (10.6). Every backward jump must be `next`, `prev` or `loop`;
//!    every loop must have one way in; a `loop` counter must count down
//!    from constants. From that, a bound on the steps of any run, if no
//!    loop steps a cursor.
//! 3. States (10.4, 10.5): abstract interpretation. The facts that change
//!    as the program runs (is a transaction open, and which kind; is a
//!    cursor closed, on no key or on a key; can a key register be NULL)
//!    flow along every edge of the control-flow graph, joined where paths
//!    meet, until nothing changes. Then every instruction is checked
//!    against what is known on all paths into it.

use crate::disasm::{instr_text, label_of};
use crate::eval::{self, Fault, fault};
use crate::jit::Counter;
use crate::op::{Instr, Op};
use crate::program::{Mode, Program, Type};
use platodb_format::Value;
use platodb_store::catalog::CATALOG;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

/// The most work the verifier does on one program (spec 10.2): one unit
/// per instruction visited, plus one per cursor and key register in the
/// state it carries. A hostile program cannot make it run, or allocate,
/// without bound; eBPF's verifier stops at 1,000,000 instructions.
pub const MAX_WORK: u64 = 1 << 24;

/// Why a program was rejected: a SQLSTATE (the code a run would have
/// raised for the same mistake), the instruction, and the rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub code: &'static str,
    pub at: Option<(usize, String)>,
    pub msg: String,
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "rejected {}: ", self.code)?;
        if let Some((i, text)) = &self.at {
            write!(f, "instruction {i} ({text}): ")?;
        }
        write!(f, "{}", self.msg)
    }
}

impl std::error::Error for Rejected {}

/// A verified program that owns its code: what a prepared statement
/// keeps between runs (chapter 12), so it is verified once, not at each
/// run. Like `Verified`, only the verifier makes one.
#[derive(Debug, Clone)]
pub struct VerifiedProgram {
    program: Program,
    bound: Option<u64>,
    loops: Vec<(usize, usize, Back)>,
    /// Chapter 23: the program's runs, counted for the JIT, and its
    /// compiled module once there is one.
    counter: Arc<Counter>,
}

impl VerifiedProgram {
    pub fn new(p: Program) -> Result<VerifiedProgram, Rejected> {
        let (bound, loops) = {
            let v = verify(&p)?;
            (v.bound, v.loops)
        };
        Ok(VerifiedProgram {
            program: p,
            bound,
            loops,
            counter: Arc::default(),
        })
    }

    pub fn program(&self) -> &Program {
        &self.program
    }

    pub fn verified(&self) -> Verified<'_> {
        Verified {
            program: &self.program,
            bound: self.bound,
            loops: self.loops.clone(),
            counter: Some(self.counter.clone()),
        }
    }
}

/// How a loop's backward jump is bounded (spec 10.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Back {
    /// `next` or `prev` on this cursor: as many times as there are keys,
    /// which only fuel can bound.
    Cursor(usize),
    /// `loop` on this register, which never holds more than `max`.
    Count { reg: usize, max: u64 },
}

/// A program the verifier accepted. Only `verify` makes one, so a
/// function that takes a `Verified` knows the checks were done.
#[derive(Debug)]
pub struct Verified<'p> {
    program: &'p Program,
    bound: Option<u64>,
    loops: Vec<(usize, usize, Back)>,
    counter: Option<Arc<Counter>>,
}

impl<'p> Verified<'p> {
    pub fn program(&self) -> &'p Program {
        self.program
    }

    /// The most instructions any run can execute, if no loop steps a
    /// cursor; then a run within its fuel needs no metering (11.10).
    pub fn bound(&self) -> Option<u64> {
        self.bound
    }

    /// Every backward jump: from, to, and what bounds it.
    pub fn loops(&self) -> &[(usize, usize, Back)] {
        &self.loops
    }

    /// Chapter 23: the counter of a prepared statement's program, or a
    /// new one for a program verified for one run.
    pub fn counter(&self) -> Arc<Counter> {
        self.counter.clone().unwrap_or_default()
    }
}

/// What is known at one point of the program, on every path to it.
/// Each field is a set of possibilities, as bits: more bits, less known.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    txn: u8,
    cur: Vec<u8>,
    /// Per tracked register (one used as a key or a row): may be NULL.
    null: Vec<bool>,
}

const NO_TXN: u8 = 1;
const READ: u8 = 2;
const WRITE: u8 = 4;
const CLOSED: u8 = 1;
const NO_KEY: u8 = 2;
const ON_KEY: u8 = 4;
/// On the place of a key that a `delete` may have removed: `key` gives
/// the key it stood on, `value` may give NULL, `next` goes on (2.3).
const HOLE: u8 = 8;
/// Chapter 19: a column cursor on a group and on one of its selected
/// rows (on a group with no row is ON_KEY).
const ON_ROW: u8 = 16;

impl State {
    /// Where two paths meet, what is known is what both know (spec
    /// 10.4): the union of the possibilities. True if anything changed.
    fn join(&mut self, o: &State) -> bool {
        let before = (self.txn, self.cur.clone(), self.null.clone());
        self.txn |= o.txn;
        for (a, b) in self.cur.iter_mut().zip(&o.cur) {
            *a |= b;
        }
        for (a, b) in self.null.iter_mut().zip(&o.null) {
            *a |= b;
        }
        before != (self.txn, self.cur.clone(), self.null.clone())
    }
}

/// Checks `p` (spec 10). The error names the lowest instruction that
/// breaks a rule, and at one instruction the first rule in the order of
/// spec 10.3 to 10.6.
pub fn verify(p: &Program) -> Result<Verified<'_>, Rejected> {
    // Spec 10.4 (chapter 12): the catalog is read-only to programs. A
    // rule about a declaration, so it names no instruction.
    for (i, c) in p.cursors.iter().enumerate() {
        if c.keyspace == CATALOG && c.mode == Mode::Write {
            let f = crate::interp::system_catalog();
            return Err(Rejected {
                code: "42501",
                at: None,
                msg: format!("{} (c{i} is a write cursor)", f.msg),
            });
        }
    }
    // Chapter 23: a group table keeps registers the program has.
    for (i, c) in p.cursors.iter().enumerate() {
        if c.mode == Mode::Group
            && let Err(m) = crate::group::parse_run(&c.keyspace, p.regs.len())
        {
            return Err(Rejected {
                code: "42P13",
                at: None,
                msg: format!("c{i}: {m}"),
            });
        }
    }
    // Chapter 19: a program that writes a column copy does not also
    // scan it: a scan holds a group's chunks, which the write changes.
    for (i, ins) in p.code.iter().enumerate() {
        if !matches!(ins.op, Op::ColPut | Op::ColDelete) {
            continue;
        }
        let ks = &p.cursors[ins.a[0] as usize].keyspace;
        let scans = p.code.iter().any(|x| {
            x.op == Op::First
                && p.cursors[x.a[0] as usize].mode == Mode::Columns
                && p.cursors[x.a[0] as usize].keyspace == *ks
        });
        if scans {
            return Err(Rejected {
                code: "42P13",
                at: Some((i, instr_text(ins))),
                msg: format!(
                    "the program writes the column copy \"{ks}\" and scans \
                     it too"
                ),
            });
        }
    }
    let mut v = Verifier::new(p);
    let loops = v.loops()?;
    let states = v.states()?;
    for (i, ins) in p.code.iter().enumerate() {
        let at = |f: Fault| Rejected {
            code: f.code.unwrap_or("42P13"),
            at: Some((i, instr_text(ins))),
            msg: f.msg,
        };
        types(p, ins).map_err(at)?;
        if let Some(f) = v.loop_errors[i].take() {
            return Err(at(f));
        }
        if let Some(s) = &states[i] {
            v.flow_rules(ins, s).map_err(at)?;
        }
    }
    let bound = v.bound(&loops);
    let loops = loops.into_iter().map(|l| (l.from, l.to, l.back)).collect();
    Ok(Verified {
        program: p,
        bound,
        loops,
        counter: None,
    })
}

struct Loop {
    from: usize,
    to: usize,
    back: Back,
    /// The instructions of the loop: those that reach `from` without
    /// passing `to`, and `to` itself (sorted).
    body: Vec<usize>,
}

struct Verifier<'p> {
    p: &'p Program,
    preds: Vec<Vec<usize>>,
    loop_errors: Vec<Option<Fault>>,
    /// The registers used as keys or rows: the only ones whose NULLs
    /// the state tracks. `slot[r]` is r's place in `State::null`.
    slot: Vec<Option<usize>>,
    tracked: usize,
    work: u64,
    /// Chapter 23: per cursor, the registers a group table loads.
    runs: Vec<Vec<usize>>,
}

/// The instructions control may go to after `ins` at `i`, ignoring
/// state; `n` (past the end) means the run ends.
fn targets(i: usize, ins: &Instr) -> Vec<usize> {
    match ins.op {
        Op::Halt | Op::Fail => vec![],
        Op::Jump => vec![ins.a[0] as usize],
        _ => match label_of(ins) {
            Some(t) => vec![i + 1, t],
            None => vec![i + 1],
        },
    }
}

impl<'p> Verifier<'p> {
    fn new(p: &'p Program) -> Self {
        let n = p.code.len();
        let mut preds = vec![Vec::new(); n];
        for (i, ins) in p.code.iter().enumerate() {
            for t in targets(i, ins) {
                if t < n && !preds[t].contains(&i) {
                    preds[t].push(i);
                }
            }
        }
        let mut slot = vec![None; p.regs.len()];
        let mut tracked = 0;
        for ins in &p.code {
            for r in key_operands(ins).into_iter().chain(key_makers(p, ins)) {
                if slot[r].is_none() {
                    slot[r] = Some(tracked);
                    tracked += 1;
                }
            }
        }
        let runs = p
            .cursors
            .iter()
            .map(|c| match c.mode {
                Mode::Group => {
                    crate::group::parse_run(&c.keyspace, p.regs.len())
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            })
            .collect();
        Verifier {
            p,
            preds,
            loop_errors: (0..n).map(|_| None).collect(),
            slot,
            tracked,
            work: 0,
            runs,
        }
    }

    fn spend(&mut self, units: u64) -> Result<(), Rejected> {
        self.work += units;
        if self.work > MAX_WORK {
            return Err(Rejected {
                code: "54000",
                at: None,
                msg: format!(
                    "the program needs more than {MAX_WORK} units of \
                     verification work"
                ),
            });
        }
        Ok(())
    }

    /// Spec 10.6: finds every loop and the rules it breaks.
    fn loops(&mut self) -> Result<Vec<Loop>, Rejected> {
        let p = self.p;
        let mut loops = Vec::new();
        for (s, ins) in p.code.iter().enumerate() {
            let Some(t) = label_of(ins).filter(|&t| t <= s) else {
                continue;
            };
            let back = match ins.op {
                // Chapter 15: a hash join goes round its probe side once
                // per batch, as many times as the data makes batches.
                Op::Next | Op::Prev | Op::NextBatch | Op::RowNext => {
                    Back::Cursor(ins.a[0] as usize)
                }
                Op::Loop => Back::Count {
                    reg: ins.a[0] as usize,
                    max: 0,
                },
                _ => {
                    self.loop_errors[s] = Some(fault(
                        "42P13",
                        format!(
                            "a jump back to instruction {t} must be a \
                             cursor step (next, prev) or a counted loop \
                             (loop)"
                        ),
                    ));
                    continue;
                }
            };
            let body = self.body(s, t)?;
            let mut l = Loop {
                from: s,
                to: t,
                back,
                body,
            };
            if let Err(f) =
                self.one_door(&l).and_then(|()| self.counter(&mut l))
            {
                self.loop_errors[s] = Some(f);
            }
            loops.push(l);
        }
        Ok(loops)
    }

    /// The natural loop of the jump from `s` back to `t`: `t`, and every
    /// instruction from which `s` can be reached without passing `t`.
    fn body(&mut self, s: usize, t: usize) -> Result<Vec<usize>, Rejected> {
        let mut seen = std::collections::BTreeSet::from([t, s]);
        let mut stack = vec![s];
        while let Some(n) = stack.pop() {
            self.spend(1)?;
            if n == t {
                continue;
            }
            for &q in &self.preds[n] {
                if seen.insert(q) {
                    stack.push(q);
                }
            }
        }
        Ok(seen.into_iter().collect())
    }

    /// A loop has one way in, its first instruction: no other
    /// instruction of the loop is the program's start or a jump target
    /// from outside it. Otherwise "once per pass through the top" does
    /// not count the passes. The door named in the error is one that
    /// control can also reach from the top, if there is one.
    fn one_door(&self, l: &Loop) -> Result<(), Fault> {
        let (n, t) = (self.p.code.len(), l.to);
        let inside = |q: &usize| l.body.binary_search(q).is_ok();
        let mut from_top = vec![false; n];
        let mut stack = vec![t];
        from_top[t] = true;
        while let Some(i) = stack.pop() {
            for x in targets(i, &self.p.code[i]) {
                if x < n && !from_top[x] && inside(&x) {
                    from_top[x] = true;
                    stack.push(x);
                }
            }
        }
        let door = |within: &dyn Fn(&usize) -> bool| {
            l.body.iter().copied().find(|&i| {
                i != t
                    && within(&i)
                    && (i == 0 || self.preds[i].iter().any(|q| !within(q)))
            })
        };
        let door = door(&|q: &usize| from_top[*q]).or_else(|| door(&inside));
        match door {
            None => Ok(()),
            Some(i) => Err(fault(
                "42P13",
                format!(
                    "the loop from instruction {} back to {t} can be \
                     entered at instruction {i}, not only at {t}",
                    l.from
                ),
            )),
        }
    }

    /// A counted loop's register only counts down from constants: it is
    /// no parameter, only `load` and `loop` write it, and no `load` of it
    /// is inside the loop. Then each pass through the top of the loop
    /// takes the jump back at most `max` times.
    fn counter(&self, l: &mut Loop) -> Result<(), Fault> {
        let Back::Count { reg: r, max } = &mut l.back else {
            return Ok(());
        };
        let p = self.p;
        if p.regs[*r].param {
            return Err(fault(
                "42P13",
                format!("r{r} counts a loop, so it cannot be a parameter"),
            ));
        }
        for (w, ins) in p.code.iter().enumerate() {
            if !ins.op.writes_reg() || ins.a[0] as usize != *r {
                continue;
            }
            let says = |what: &str| {
                let (t, text) = (l.to, instr_text(ins));
                format!(
                    "r{r} counts the loop back to instruction {t}, but \
                     instruction {w} ({text}) {what}"
                )
            };
            match ins.op {
                Op::Loop => {}
                Op::Load if l.body.binary_search(&w).is_ok() => {
                    return Err(fault(
                        "42P13",
                        says("sets it inside the loop"),
                    ));
                }
                Op::Load => {
                    if let Value::Int(k) = p.consts[ins.a[1] as usize] {
                        *max = (*max).max(k.max(0) as u64);
                    }
                }
                _ => return Err(fault("42P13", says("writes it"))),
            }
        }
        Ok(())
    }

    /// The most instructions a run executes: each instruction runs at
    /// most once per pass of every loop around it, and a loop makes at
    /// most 1 + max passes per time it is entered. None if a loop steps
    /// a cursor: the data decides how often.
    fn bound(&self, loops: &[Loop]) -> Option<u64> {
        // Chapter 17: `expand` copies as many edges as the vertex has,
        // a loop inside one instruction, which only fuel can bound.
        // Chapter 19: so does a column instruction, over a group's rows.
        if self
            .p
            .code
            .iter()
            .any(|i| i.op == Op::Expand || i.op.is_column())
        {
            return None;
        }
        let mut passes = vec![1u64; self.p.code.len()];
        let mut heads: Vec<usize> = loops.iter().map(|l| l.to).collect();
        heads.sort();
        heads.dedup();
        for h in heads {
            let mut times = 1u64;
            let mut body = Vec::new();
            for l in loops.iter().filter(|l| l.to == h) {
                match l.back {
                    Back::Cursor(_) => return None,
                    Back::Count { max, .. } => {
                        times = times.saturating_add(max);
                    }
                }
                body.extend_from_slice(&l.body);
            }
            body.sort();
            body.dedup();
            for i in body {
                passes[i] = passes[i].saturating_mul(times);
            }
        }
        Some(passes.iter().fold(0u64, |a, &b| a.saturating_add(b)))
    }

    /// Spec 10.4 and 10.5: the state before each instruction, on all
    /// paths from the start, by abstract interpretation to a fixpoint.
    /// None for an instruction no path reaches.
    fn states(&mut self) -> Result<Vec<Option<State>>, Rejected> {
        let n = self.p.code.len();
        let mut st: Vec<Option<State>> = vec![None; n];
        if n == 0 {
            return Ok(st);
        }
        // The start: no transaction, every cursor closed, and every
        // register NULL, parameters included (an argument may be NULL).
        st[0] = Some(State {
            txn: NO_TXN,
            cur: vec![CLOSED; self.p.cursors.len()],
            null: vec![true; self.tracked],
        });
        let unit = 1 + (self.p.cursors.len() + self.tracked) as u64;
        let mut queue = VecDeque::from([0]);
        let mut queued = vec![false; n];
        queued[0] = true;
        while let Some(i) = queue.pop_front() {
            queued[i] = false;
            self.spend(unit)?;
            let s = st[i].clone().expect("queued states exist");
            for (t, s2) in self.after(i, &s) {
                if t >= n {
                    continue;
                }
                let changed = match &mut st[t] {
                    Some(old) => old.join(&s2),
                    none => {
                        *none = Some(s2);
                        true
                    }
                };
                if changed && !queued[t] {
                    queued[t] = true;
                    queue.push_back(t);
                }
            }
        }
        Ok(st)
    }

    /// The transfer function: the state after instruction `i`, on each
    /// edge out of it. A positioning instruction leaves its cursor on a
    /// key on one edge and on no key on the other.
    fn after(&self, i: usize, s: &State) -> Vec<(usize, State)> {
        let ins = &self.p.code[i];
        let [a, b, _] = ins.a.map(|x| x as usize);
        let mut s = s.clone();
        // Chapter 23: `group`, `first` and `next` on a group table load
        // the registers it keeps, which may be NULL.
        if matches!(ins.op, Op::Group | Op::First | Op::Next) {
            for &r in self.runs.get(a).into_iter().flatten() {
                if let Some(k) = self.slot[r] {
                    s.null[k] = true;
                }
            }
        }
        let with = |s: &State, c: usize, v: u8| {
            let mut s = s.clone();
            s.cur[c] = v;
            s
        };
        match ins.op {
            Op::Halt | Op::Fail => return vec![],
            Op::Jump => return vec![(a, s)],
            // Found: the table cursor is on the row. Not found: on no
            // key; or, if the index entry named no row, where it was.
            Op::IndexSeek => {
                let c = ins.a[2] as usize;
                let missed = s.cur[a] | NO_KEY;
                return vec![
                    (i + 1, with(&s, a, ON_KEY)),
                    (c, with(&s, a, missed)),
                ];
            }
            Op::JumpIfNull => {
                // Past the jump the register is not NULL.
                let mut past = s.clone();
                if let Some(k) = self.slot[a] {
                    past.null[k] = false;
                }
                return vec![(i + 1, past), (b, s)];
            }
            Op::JumpIf | Op::JumpIfNot | Op::Loop => {
                return vec![(i + 1, s.clone()), (b, s)];
            }
            // Chapter 16: filled, the item cursor stands before its
            // first item; on an error it has none, on either edge.
            Op::JsonPath => {
                let s = with(&s, a, NO_KEY);
                return vec![(i + 1, s.clone()), (ins.a[2] as usize, s)];
            }
            Op::First | Op::Last => {
                return vec![
                    (i + 1, with(&s, a, ON_KEY)),
                    (b, with(&s, a, NO_KEY)),
                ];
            }
            Op::SeekGe | Op::SeekLe | Op::SeekEq => {
                let c = ins.a[2] as usize;
                return vec![
                    (i + 1, with(&s, a, ON_KEY)),
                    (c, with(&s, a, NO_KEY)),
                ];
            }
            // A new group or an old one: on it either way.
            Op::Group => {
                let s = with(&s, a, ON_KEY);
                return vec![(i + 1, s.clone()), (ins.a[2] as usize, s)];
            }
            // Between batches a hash table stands on no pair.
            Op::NextBatch => {
                return vec![
                    (i + 1, with(&s, a, NO_KEY)),
                    (b, with(&s, a, NO_KEY)),
                ];
            }
            // Chapter 19: on the group's first selected row, or on none.
            Op::RowFirst => {
                return vec![
                    (i + 1, with(&s, a, ON_ROW)),
                    (b, with(&s, a, ON_KEY)),
                ];
            }
            Op::RowNext => {
                return vec![
                    (i + 1, with(&s, a, ON_KEY)),
                    (b, with(&s, a, ON_ROW)),
                ];
            }
            // A filter leaves the cursor on its group, on no row.
            Op::SelEq | Op::SelLt | Op::SelLe | Op::SelGt | Op::SelGe => {
                s.cur[a] = ON_KEY;
            }
            // The jump is taken when the step found a key.
            Op::Next | Op::Prev => {
                return vec![
                    (i + 1, with(&s, a, NO_KEY)),
                    (b, with(&s, a, ON_KEY)),
                ];
            }
            Op::Begin => {
                s.txn = if a == 1 { WRITE } else { READ };
                s.cur.fill(CLOSED);
            }
            Op::Commit | Op::Rollback => {
                s.txn = NO_TXN;
                s.cur.fill(CLOSED);
            }
            Op::Open => s.cur[a] = NO_KEY,
            // Chapter 17: the sorter is filled and stands before its
            // first pair; the keyspace cursor is wherever the walk over
            // the vertex's keys stopped: on a key, or on none.
            Op::Expand => {
                s.cur[a] = NO_KEY;
                s.cur[b] = ON_KEY | NO_KEY;
            }
            Op::Close => s.cur[a] = CLOSED,
            // Any cursor may stand on the key a delete removes; but not
            // a sorter, whose pairs no delete touches.
            Op::Delete => {
                for (i, c) in s.cur.iter_mut().enumerate() {
                    let mode = self.p.cursors[i].mode;
                    if *c & ON_KEY != 0
                        && !mode.is_temp()
                        && mode != Mode::Columns
                    {
                        *c |= HOLE;
                    }
                }
            }
            _ => {}
        }
        if ins.op.writes_reg()
            && let Some(k) = self.slot[a]
        {
            s.null[k] = match ins.op {
                Op::Value => s.cur[ins.a[1] as usize] & HOLE != 0,
                // Not NULL when what they are made from is not.
                Op::DescKey => self.may_be_null(&s, b),
                Op::Concat => {
                    self.may_be_null(&s, b)
                        || self.may_be_null(&s, ins.a[2] as usize)
                }
                _ => !self.never_null(ins),
            };
        }
        if matches!(ins.op, Op::JsonScalar | Op::JsonOne) {
            return vec![(i + 1, s.clone()), (ins.a[2] as usize, s)];
        }
        vec![(i + 1, s)]
    }

    fn may_be_null(&self, s: &State, r: usize) -> bool {
        self.slot[r].is_none_or(|k| s.null[k])
    }

    /// Does this instruction always write a value, never NULL, into its
    /// first register? Only these make a key register safe to use.
    fn never_null(&self, ins: &Instr) -> bool {
        match ins.op {
            Op::MakeKey | Op::MakeRow | Op::Key => true,
            Op::Load => {
                !matches!(self.p.consts[ins.a[1] as usize], Value::Null)
            }
            _ => false,
        }
    }

    /// The rules that depend on the state before `ins` (spec 10.4,
    /// 10.5), in that order: the transaction, then cursors, then NULL
    /// keys. "is not" when it holds on no path, "may not" when on some.
    fn flow_rules(&self, ins: &Instr, s: &State) -> Result<(), Fault> {
        let [a, _, _] = ins.a.map(|x| x as usize);
        let no_txn = |s: &State| {
            if s.txn & NO_TXN == 0 {
                return Ok(());
            }
            let may = if s.txn == NO_TXN { "is" } else { "may be" };
            Err(fault(
                "25P01",
                format!("there {may} no transaction in progress"),
            ))
        };
        match ins.op {
            Op::Begin if s.txn != NO_TXN => {
                let may = if s.txn & NO_TXN == 0 { "is" } else { "may be" };
                return Err(fault(
                    "25001",
                    format!("there {may} already a transaction in progress"),
                ));
            }
            Op::Commit | Op::Rollback => no_txn(s)?,
            // Its reference program opens the sorter, then seeks the
            // keyspace cursor (spec 9.3).
            Op::Expand => {
                no_txn(s)?;
                let c = ins.a[1] as usize;
                open(c, s.cur[c])?;
            }
            Op::Open => {
                no_txn(s)?;
                if self.p.cursors[a].mode == Mode::Write && s.txn & READ != 0 {
                    let what =
                        if s.txn == READ { "a" } else { "what may be a" };
                    return Err(fault(
                        "25006",
                        format!(
                            "cannot open a write cursor in {what} read-only \
                             transaction"
                        ),
                    ));
                }
            }
            Op::IndexSeek => {
                open(a, s.cur[a])?;
                let c = ins.a[1] as usize;
                on_key(c, s.cur[c])?;
            }
            Op::First
            | Op::Last
            | Op::SeekGe
            | Op::SeekLe
            | Op::SeekEq
            | Op::Put
            | Op::Insert
            | Op::Delete
            | Op::NextBatch
            | Op::Group => open(a, s.cur[a])?,
            Op::Next | Op::Prev => on_key(a, s.cur[a])?,
            Op::Key | Op::Value => {
                let c = ins.a[1] as usize;
                on_key(c, s.cur[c])?;
            }
            Op::JsonWrap | Op::JsonOne => {
                let c = ins.a[1] as usize;
                open(c, s.cur[c])?;
            }
            // Chapter 19: a column cursor on a group, or on a row.
            Op::RowFirst
            | Op::SelEq
            | Op::SelLt
            | Op::SelLe
            | Op::SelGt
            | Op::SelGe => on_key(a, s.cur[a])?,
            Op::SelCount
            | Op::ColCount
            | Op::ColSum
            | Op::ColMin
            | Op::ColMax => {
                let c = ins.a[1] as usize;
                on_key(c, s.cur[c])?;
            }
            Op::RowNext => on_row(a, s.cur[a])?,
            Op::Col => {
                let c = ins.a[1] as usize;
                on_row(c, s.cur[c])?;
            }
            Op::ColPut | Op::ColDelete => {
                no_txn(s)?;
                open(a, s.cur[a])?;
                if s.txn & READ != 0 {
                    let what =
                        if s.txn == READ { "a" } else { "what may be a" };
                    return Err(fault(
                        "25006",
                        format!(
                            "{} writes, in {what} read-only transaction",
                            ins.op.name()
                        ),
                    ));
                }
            }
            _ => {}
        }
        for r in key_operands(ins) {
            let k = self.slot[r].expect("key operands are tracked");
            if s.null[k] {
                return Err(fault(
                    "42804",
                    format!("r{r} may be NULL here, and a key or a row cannot"),
                ));
            }
        }
        Ok(())
    }
}

fn open(c: usize, s: u8) -> Result<(), Fault> {
    match s {
        _ if s & CLOSED == 0 => Ok(()),
        CLOSED => Err(fault("24000", format!("cursor c{c} is not open"))),
        _ => Err(fault("24000", format!("cursor c{c} may not be open"))),
    }
}

/// Chapter 19: a column cursor on one of its group's selected rows.
fn on_row(c: usize, s: u8) -> Result<(), Fault> {
    open(c, s)?;
    match s {
        ON_ROW => Ok(()),
        _ if s & ON_ROW == 0 => Err(fault(
            "24000",
            format!("column cursor c{c} is not on a row"),
        )),
        _ => Err(fault(
            "24000",
            format!("column cursor c{c} may not be on a row"),
        )),
    }
}

fn on_key(c: usize, s: u8) -> Result<(), Fault> {
    open(c, s)?;
    match s {
        _ if s & NO_KEY == 0 => Ok(()),
        NO_KEY => Err(fault(
            "24000",
            format!("cursor c{c} is not positioned on a key"),
        )),
        _ => Err(fault(
            "24000",
            format!("cursor c{c} may not be positioned on a key"),
        )),
    }
}

/// The registers an instruction reads as a key or a row.
fn key_operands(ins: &Instr) -> Vec<usize> {
    let [_, b, c] = ins.a.map(|x| x as usize);
    match ins.op {
        Op::SeekGe | Op::SeekLe | Op::SeekEq | Op::Delete => vec![b],
        Op::Group => vec![b],
        Op::Put | Op::Insert | Op::ColPut => vec![b, c],
        Op::ColDelete => vec![b],
        _ => vec![],
    }
}

/// Registers that make keys from other keys (`desc_key`, `concat` of
/// bytes): tracked too, so that a key made from keys that are not NULL
/// is known not to be NULL either.
fn key_makers(p: &Program, ins: &Instr) -> Vec<usize> {
    let [a, b, c] = ins.a.map(|x| x as usize);
    let bytes = |r: usize| p.regs.get(r).is_some_and(|d| d.ty == Type::Bytes);
    match ins.op {
        Op::DescKey => vec![a, b],
        Op::Concat if bytes(a) => vec![a, b, c],
        _ => vec![],
    }
}

/// One value of each type: what the verifier hands to the interpreter's
/// `eval` functions to learn what an instruction does with the types its
/// registers are declared with. Whether those functions accept a type is
/// decided by the type alone, never by the value, and none of these
/// values makes them fail for any other reason (a test checks every
/// combination).
pub(crate) fn witness(t: Type) -> Value {
    match t {
        Type::Bool => Value::Bool(true),
        Type::Int => Value::Int(1),
        Type::Float => Value::Float(1.0),
        Type::Text => Value::Text("a".into()),
        Type::Bytes => Value::Bytes(Vec::new()),
        Type::Timestamp => Value::Timestamp(0),
        // The document `null`: one byte, tag 0 (spec 3.3).
        Type::Json => Value::Json(vec![0]),
    }
}

/// An error from `eval` on witnesses: a type error, or a bug here.
fn type_error(f: Fault) -> Fault {
    match f.code {
        Some("42804" | "42883" | "42846") => f,
        _ => panic!("a witness value made eval fail: {}", f.msg),
    }
}

/// Spec 10.3: the rules of one instruction that its registers' declared
/// types decide.
fn types(p: &Program, ins: &Instr) -> Result<(), Fault> {
    let [a, b, c] = ins.a.map(|x| x as usize);
    let ty = |r: usize| p.regs[r].ty;
    let w = |r: usize| witness(ty(r));
    let bytes = |r: usize, what: &str| {
        if ty(r) == Type::Bytes {
            return Ok(());
        }
        let t = ty(r).name();
        Err(fault(
            "42804",
            format!("r{r} should hold {what}, it is {t}"),
        ))
    };
    // Spec 2.3.1, 2.3.2 (chapters 14, 15): what a sorter or a hash
    // table does not do.
    if let Some(c) = crate::interp::temp_misuse(p, ins) {
        return Err(crate::interp::not_for_temp(p, ins, c));
    }
    // The value the instruction writes into r`a`, as one of its type.
    let made: Option<Value> = match ins.op {
        // Text to any type: whether it converts is the text's business,
        // which only the run knows (22P02); the type is never wrong.
        Op::Cast if ty(b) == Type::Text => None,
        // Bytes to json: only a valid encoding converts (22P03).
        Op::Cast if ty(b) == Type::Bytes && ty(a) == Type::Json => None,
        Op::StartsWith => {
            Some(eval::starts_with(&w(b), &w(c)).map_err(type_error)?)
        }
        Op::Concat => Some(eval::concat(&w(b), &w(c)).map_err(type_error)?),
        Op::Like => Some(eval::like(&w(b), &w(c)).map_err(type_error)?),
        Op::DescKey => Some(eval::desc_key(&w(b)).map_err(type_error)?),
        Op::Fail => {
            let (x, y) = (&p.consts[a], &p.consts[b]);
            match (x, y) {
                (Value::Text(code), Value::Text(_)) => {
                    if crate::interp::fail_code(code).is_none() {
                        return Err(fault(
                            "42P13",
                            format!(
                                "fail raises one of {}, not '{code}'",
                                crate::interp::FAIL_CODES.join(", ")
                            ),
                        ));
                    }
                }
                _ => {
                    return Err(fault(
                        "42804",
                        "fail takes a SQLSTATE and a message, both text",
                    ));
                }
            }
            None
        }
        Op::Load => Some(p.consts[b].clone()),
        Op::Move => Some(w(b)),
        Op::Cast => Some(eval::cast(&w(b), ty(a)).map_err(type_error)?),
        Op::And | Op::Or => {
            Some(eval::logic(ins.op, &w(b), &w(c)).map_err(type_error)?)
        }
        Op::Not => Some(eval::not(&w(b)).map_err(type_error)?),
        Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
            Some(eval::compare(ins.op, &w(b), &w(c)))
        }
        Op::IsDistinct => Some(eval::is_distinct(&w(b), &w(c))),
        Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => {
            Some(eval::arith(ins.op, &w(b), &w(c)).map_err(type_error)?)
        }
        Op::Neg => Some(eval::neg(&w(b)).map_err(type_error)?),
        Op::Length => Some(eval::length(&w(b)).map_err(type_error)?),
        Op::LowerAscii => Some(eval::lower_ascii(&w(b)).map_err(type_error)?),
        Op::Now => Some(Value::Timestamp(0)),
        Op::Random => Some(Value::Int(0)),
        // An item cursor's value is a part of a document (chapter 16).
        Op::Value if p.cursors[b].mode == Mode::Items => {
            Some(witness(Type::Json))
        }
        Op::MakeKey | Op::MakeRow | Op::Key | Op::Value => {
            Some(Value::Bytes(Vec::new()))
        }
        // Spec 8.2.12 (chapter 16).
        Op::JsonPath | Op::JsonScalar if ty(b) != Type::Json => {
            let (op, t) = (ins.op.name(), ty(b).name());
            return Err(fault(
                "42804",
                format!("{op} reads a json register, r{b} is {t}"),
            ));
        }
        Op::JsonScalar if matches!(ty(a), Type::Json | Type::Bytes) => {
            let t = ty(a).name();
            return Err(fault(
                "42804",
                format!(
                    "json_scalar gives bool, int, float, text or \
                     timestamp, r{a} is {t}"
                ),
            ));
        }
        Op::JsonWrap if c > 1 => {
            return Err(fault(
                "42P13",
                format!(
                    "json_wrap takes 0 (always) or 1 (if more than \
                         one item), not {c}"
                ),
            ));
        }
        Op::JsonWrap | Op::JsonOne => Some(witness(Type::Json)),
        // What a stored row holds is data: the run checks it (2.2).
        Op::Column | Op::KeyColumn => {
            if ty(b) != Type::Bytes {
                let (op, t) = (ins.op.name(), ty(b).name());
                return Err(fault(
                    "42804",
                    format!("{op} reads bytes, not {t}"),
                ));
            }
            None
        }
        Op::JumpIf | Op::JumpIfNot if ty(a) != Type::Bool => {
            let (op, t) = (ins.op.name(), ty(a).name());
            return Err(fault(
                "42804",
                format!("{op} tests a bool, r{a} is {t}"),
            ));
        }
        Op::Loop if ty(a) != Type::Int => {
            let t = ty(a).name();
            return Err(fault(
                "42804",
                format!("loop counts an int, r{a} is {t}"),
            ));
        }
        Op::SeekGe | Op::SeekLe | Op::SeekEq | Op::Group => {
            bytes(b, "a key")?;
            None
        }
        // Spec 10.3 (chapter 13): a program that declares its results
        // emits exactly those columns, each from a register of the
        // declared type, so a client can trust the metadata.
        Op::Emit if !p.results.is_empty() => {
            let n = p.results.len();
            if b != n {
                return Err(fault(
                    "42804",
                    format!("emit gives {b} columns, the results are {n}"),
                ));
            }
            for (i, r) in p.results.iter().enumerate() {
                if ty(a + i) != r.ty {
                    let (t, d) = (ty(a + i).name(), r.ty.name());
                    return Err(fault(
                        "42804",
                        format!(
                            "r{} is {t}, result {i} ({}) is {d}",
                            a + i,
                            r.name
                        ),
                    ));
                }
            }
            None
        }
        // Chapter 19: counts are ints; what a column holds is data.
        Op::SelCount | Op::ColCount => Some(Value::Int(0)),
        Op::ColPut | Op::ColDelete => {
            bytes(b, "a key")?;
            if ins.op == Op::ColPut {
                bytes(c, "a row")?;
            }
            None
        }
        Op::Put | Op::Insert | Op::Delete => {
            bytes(b, "a key")?;
            if ins.op != Op::Delete {
                bytes(c, "a row")?;
            }
            // Spec 10.5: only a write cursor writes; a sorter or a hash
            // table takes pairs with `put` in any transaction (chapters
            // 14 and 15).
            let temp = p.cursors[a].mode.is_temp();
            if p.cursors[a].mode != Mode::Write && !temp {
                return Err(fault(
                    "25006",
                    format!("cannot write through read cursor c{a}"),
                ));
            }
            None
        }
        _ => None,
    };
    if let Some(t) = made.as_ref().and_then(Type::of)
        && t != ty(a)
    {
        let d = ty(a).name();
        return Err(fault(
            "42804",
            format!("r{a} is {d}, the value is {}", t.name()),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::op::OPS;
    use crate::program::TYPES;

    /// Every type pair for every value-computing instruction: the
    /// witnesses give a value or a type error, never anything else, so
    /// `type_error` never panics.
    #[test]
    fn witnesses_only_ever_give_type_errors() {
        let ok = |r: Result<Value, Fault>| match r {
            Ok(_) => true,
            Err(f) => matches!(f.code, Some("42804" | "42883" | "42846")),
        };
        for (x, _) in TYPES {
            for (y, _) in TYPES {
                let (a, b) = (witness(x), witness(y));
                for (op, ..) in OPS {
                    match op {
                        Op::And | Op::Or => {
                            assert!(ok(eval::logic(*op, &a, &b)))
                        }
                        Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem => {
                            assert!(ok(eval::arith(*op, &a, &b)), "{op:?}")
                        }
                        _ => {}
                    }
                }
                // From text, the value decides (22P02): not a type rule.
                let bytes_to_json = x == Type::Bytes && y == Type::Json;
                if x != Type::Text && !bytes_to_json {
                    assert!(ok(eval::cast(&a, y)), "{x:?} to {y:?}");
                }
                assert!(ok(eval::concat(&a, &b)) && ok(eval::like(&a, &b)));
                assert!(ok(eval::starts_with(&a, &b)));
            }
            let a = witness(x);
            assert!(ok(eval::not(&a)) && ok(eval::neg(&a)));
            assert!(ok(eval::length(&a)) && ok(eval::lower_ascii(&a)));
            assert!(ok(eval::desc_key(&a)));
        }
    }
}
