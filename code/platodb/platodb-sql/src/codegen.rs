//! **Code generation**: a bound statement in, a program out. The
//! generator allocates registers, cursors and constants as the kv front
//! end of chapter 12 does, and writes the instructions a person would
//! write by hand for the same statement. It does no search for a better
//! program (that is chapter 15's planner); its one choice is between
//! walking the whole table and seeking one key, when the WHERE clause
//! gives every column of the primary key. Chapter 14 adds a second
//! choice, by fixed rules: the longest prefix of the primary key or of
//! an index that the WHERE clause fixes with `=` (`query.rs`).

use crate::bind::TExpr;
use platodb_format::{Value, row};
use platodb_vm::op::{Arg, Instr, Op};
use platodb_vm::program::{
    CursorDecl, Mode, Program, RegDecl, ResultCol, Type,
};

pub const READ: u32 = 0;
pub const WRITE: u32 = 1;

pub struct Gen {
    pub p: Program,
    /// Load constants once, before the loop, into registers of their
    /// own (SQLite's prologue does the same); otherwise load each where
    /// it is used.
    pub hoist: bool,
    /// The register a hoisted constant lives in, by its encoding.
    consts: Vec<(Vec<u8>, Type, u32)>,
    /// The register holding each table column, once loaded.
    pub home: Vec<Option<u32>>,
    /// The first parameter register; parameter n is `params + n`.
    pub params: u32,
    /// Chapter 14: the register of each aggregate's value and of each
    /// GROUP BY expression's value, in the current group.
    pub aggs: Vec<u32>,
    pub groups: Vec<u32>,
    /// Jumps to a `fail` (a constraint broken): the instruction, and the
    /// SQLSTATE and message. `finish` writes the fails after the end.
    fails: Vec<(usize, &'static str, String)>,
    /// Chapter 15: what the planner may use.
    pub opts: crate::plan::Options,
    /// Chapter 17: each constant of the pool by its encoding, so that
    /// `konst` finds one in one lookup; `pooled` constants are in it.
    pool: std::collections::HashMap<Vec<u8>, u32>,
    pooled: usize,
}

impl Gen {
    pub fn new(name: String) -> Gen {
        Gen {
            p: Program {
                name,
                consts: Vec::new(),
                regs: Vec::new(),
                cursors: Vec::new(),
                code: Vec::new(),
                results: Vec::new(),
            },
            hoist: false,
            consts: Vec::new(),
            home: Vec::new(),
            params: 0,
            aggs: Vec::new(),
            groups: Vec::new(),
            fails: Vec::new(),
            opts: crate::plan::Options::default(),
            pool: std::collections::HashMap::new(),
            pooled: 0,
        }
    }

    /// A sorter (chapter 14): a cursor on no keyspace.
    pub fn sorter(&mut self) -> u32 {
        self.cursor("", Mode::Sort)
    }

    /// Sets the label operand of the jump at `at` to `target`, whatever
    /// slot the instruction keeps its label in.
    pub fn patch_label(&mut self, at: usize, target: u32) {
        let mut slot = 0;
        for arg in self.p.code[at].op.args() {
            if *arg == Arg::Label {
                self.p.code[at].a[slot] = target;
                return;
            }
            slot += if *arg == Arg::Regs { 2 } else { 1 };
        }
        panic!("instruction {at} has no label");
    }

    /// `jump_if_null r` to a `fail` with this error, written at the end.
    pub fn fail_if_null(&mut self, r: u32, code: &'static str, msg: String) {
        let j = self.op(Op::JumpIfNull, [r, 0, 0]);
        self.fails.push((j, code, msg));
    }

    /// A jump (already written at `at`) to a `fail` with this error.
    pub fn fail_from(&mut self, at: usize, code: &'static str, msg: String) {
        self.fails.push((at, code, msg));
    }

    /// The program, with one `fail` after its `halt` per distinct error
    /// that a jump goes to. A program with no fails ends as before.
    pub fn finish(mut self) -> Program {
        let fails = std::mem::take(&mut self.fails);
        let mut done: Vec<(&'static str, String, u32)> = Vec::new();
        for (at, code, msg) in fails {
            let to = match done.iter().find(|d| d.0 == code && d.1 == msg) {
                Some(d) => d.2,
                None => {
                    let c = self.konst(Value::Text(code.into()));
                    let m = self.konst(Value::Text(msg.clone()));
                    let here = self.op(Op::Fail, [c, m, 0]) as u32;
                    done.push((code, msg, here));
                    here
                }
            };
            self.patch_label(at, to);
        }
        self.p
    }

    pub fn reg(&mut self, ty: Type) -> u32 {
        self.p.regs.push(RegDecl { ty, param: false });
        self.p.regs.len() as u32 - 1
    }

    /// Consecutive registers of these types; returns the first.
    pub fn regs(&mut self, tys: &[Type], param: bool) -> u32 {
        let first = self.p.regs.len() as u32;
        for &ty in tys {
            self.p.regs.push(RegDecl { ty, param });
        }
        first
    }

    pub fn cursor(&mut self, keyspace: &str, mode: Mode) -> u32 {
        self.p.cursors.push(CursorDecl {
            keyspace: keyspace.into(),
            mode,
        });
        self.p.cursors.len() as u32 - 1
    }

    pub fn result(&mut self, name: &str, ty: Type) {
        self.p.results.push(ResultCol {
            name: name.into(),
            ty,
        });
    }

    /// The pool index of a constant: one entry per distinct encoding,
    /// the first with it. Chapter 17: found in a map of the encodings,
    /// not by encoding the whole pool again for every constant, which
    /// made a statement of N constants cost N * N encodings (an INSERT
    /// of a thousand rows, a million). The pool and its order are the
    /// same as before, so every program is too.
    pub fn konst(&mut self, v: Value) -> u32 {
        // Constants put in the pool some other way join the map first.
        while self.pooled < self.p.consts.len() {
            let c = &self.p.consts[self.pooled];
            let e = row::encode(std::slice::from_ref(c));
            self.pool.entry(e).or_insert(self.pooled as u32);
            self.pooled += 1;
        }
        let enc = row::encode(std::slice::from_ref(&v));
        if let Some(&i) = self.pool.get(&enc) {
            return i;
        }
        self.p.consts.push(v);
        let i = self.p.consts.len() as u32 - 1;
        self.pool.insert(enc, i);
        self.pooled += 1;
        i
    }

    pub fn op(&mut self, op: Op, a: [u32; 3]) -> usize {
        self.p.code.push(Instr { op, a });
        self.p.code.len() - 1
    }

    pub fn here(&self) -> u32 {
        self.p.code.len() as u32
    }

    /// Sets operand slot `slot` of instruction `at` to a jump target
    /// known only now.
    pub fn patch(&mut self, at: usize, slot: usize, target: u32) {
        self.p.code[at].a[slot] = target;
    }

    /// Loads every non-NULL constant of `e` into a register of its own,
    /// now, so that a loop reuses it instead of loading it per row.
    pub fn hoist(&mut self, e: &TExpr) {
        match e {
            TExpr::Const(Value::Null, _) => {}
            TExpr::Const(v, t) => {
                let enc = row::encode(std::slice::from_ref(v));
                if !self.consts.iter().any(|c| c.0 == enc && c.1 == *t) {
                    let r = self.reg(*t);
                    let k = self.konst(v.clone());
                    self.op(Op::Load, [r, k, 0]);
                    self.consts.push((enc, *t, r));
                }
            }
            TExpr::Unary(_, a, _) | TExpr::Cast(a, _) | TExpr::IsNull(a, _) => {
                self.hoist(a)
            }
            TExpr::Binary(_, a, b, _) | TExpr::Distinct(a, b, _) => {
                self.hoist(a);
                self.hoist(b);
            }
            TExpr::Json(j) => {
                self.hoist(&j.doc);
                for e in j.defaults() {
                    self.hoist(e);
                }
            }
            _ => {}
        }
    }

    /// A constant's register: hoisted if hoisting, else loaded now.
    pub fn constant(&mut self, v: Value, t: Type) -> u32 {
        let e = TExpr::Const(v, t);
        if self.hoist {
            self.hoist(&e);
        }
        self.value(&e)
    }

    /// A register that holds the value of `e`: a parameter's, a column's
    /// or a hoisted constant's own register, or a new one computed now.
    pub fn value(&mut self, e: &TExpr) -> u32 {
        match e {
            TExpr::Param(n, _) => self.params + *n as u32,
            TExpr::Column(c, _) => self.home[*c].expect("column loaded"),
            TExpr::Agg(i, _) => self.aggs[*i],
            TExpr::Group(i, _) => self.groups[*i],
            // A register nothing writes holds NULL for the whole run.
            TExpr::Const(Value::Null, t) => self.reg(*t),
            TExpr::Const(v, t) if self.hoist => {
                let enc = row::encode(std::slice::from_ref(v));
                self.consts
                    .iter()
                    .find(|c| c.0 == enc && c.1 == *t)
                    .map(|c| c.2)
                    .expect("constant hoisted")
            }
            _ => {
                let r = self.reg(e.ty());
                self.compute(e, r);
                r
            }
        }
    }

    /// Computes `e` into register `dst`, whose type is `e`'s.
    pub fn compute(&mut self, e: &TExpr, dst: u32) {
        match e {
            TExpr::Const(v, _) if !self.hoist => {
                let k = self.konst(v.clone());
                self.op(Op::Load, [dst, k, 0]);
            }
            TExpr::Const(..)
            | TExpr::Param(..)
            | TExpr::Column(..)
            | TExpr::Agg(..)
            | TExpr::Group(..) => {
                let r = self.value(e);
                if r != dst {
                    self.op(Op::Move, [dst, r, 0]);
                }
            }
            TExpr::Unary(op, a, _) => {
                let a = self.value(a);
                self.op(*op, [dst, a, 0]);
            }
            TExpr::Binary(op, a, b, _) => {
                let a = self.value(a);
                let b = self.value(b);
                self.op(*op, [dst, a, b]);
            }
            TExpr::Distinct(a, b, not) => {
                let a = self.value(a);
                let b = self.value(b);
                self.op(Op::IsDistinct, [dst, a, b]);
                if *not {
                    self.op(Op::Not, [dst, dst, 0]);
                }
            }
            // x IS NULL is x not distinct from NULL (spec 11.2).
            TExpr::IsNull(a, not) => {
                let null = TExpr::Const(Value::Null, a.ty());
                let a = self.value(a);
                let n = self.value(&null);
                self.op(Op::IsDistinct, [dst, a, n]);
                if !*not {
                    self.op(Op::Not, [dst, dst, 0]);
                }
            }
            TExpr::Cast(a, _) => {
                let a = self.value(a);
                self.op(Op::Cast, [dst, a, 0]);
            }
            TExpr::Now => {
                self.op(Op::Now, [dst, 0, 0]);
            }
            TExpr::Json(j) => crate::json::compute(self, j, dst),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chapter 17: the pool keeps one entry per distinct encoding, in
    /// the order constants first came, as the linear search did; and a
    /// statement of many constants costs one encoding per constant.
    #[test]
    fn konst_pools_each_encoding_once_in_first_order() {
        let mut g = Gen::new("t".into());
        let vals = [
            Value::Int(7),
            Value::Text("a".into()),
            Value::Int(7),
            Value::Null,
            Value::Text("a".into()),
            Value::Int(8),
            Value::Null,
        ];
        let got: Vec<u32> = vals.iter().map(|v| g.konst(v.clone())).collect();
        assert_eq!(got, [0, 1, 0, 2, 1, 3, 2]);
        assert_eq!(g.p.consts.len(), 4);
        // A constant put in the pool directly is found, at its place.
        g.p.consts.push(Value::Int(9));
        assert_eq!(g.konst(Value::Int(9)), 4);
        assert_eq!(g.konst(Value::Int(10)), 5);
        // Many: the same indexes the old search gave, quickly.
        let mut g = Gen::new("t".into());
        for i in 0..100_000 {
            assert_eq!(g.konst(Value::Int(i % 50_000)), (i % 50_000) as u32);
        }
        assert_eq!(g.p.consts.len(), 50_000);
    }
}
