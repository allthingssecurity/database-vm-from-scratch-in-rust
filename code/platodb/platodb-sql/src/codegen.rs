//! **Code generation**: a bound statement in, a program out. The
//! generator allocates registers, cursors and constants as the kv front
//! end of chapter 12 does, and writes the instructions a person would
//! write by hand for the same statement. It does no search for a better
//! program (that is chapter 15's planner); its one choice is between
//! walking the whole table and seeking one key, when the WHERE clause
//! gives every column of the primary key.

use crate::bind::TExpr;
use platodb_format::{Value, row};
use platodb_vm::op::{Instr, Op};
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
        }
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

    /// The pool index of a constant: one entry per distinct encoding.
    pub fn konst(&mut self, v: Value) -> u32 {
        let enc = row::encode(std::slice::from_ref(&v));
        let found = self
            .p
            .consts
            .iter()
            .position(|c| row::encode(std::slice::from_ref(c)) == enc);
        match found {
            Some(i) => i as u32,
            None => {
                self.p.consts.push(v);
                self.p.consts.len() as u32 - 1
            }
        }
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
            _ => {}
        }
    }

    /// A register that holds the value of `e`: a parameter's, a column's
    /// or a hoisted constant's own register, or a new one computed now.
    pub fn value(&mut self, e: &TExpr) -> u32 {
        match e {
            TExpr::Param(n, _) => self.params + *n as u32,
            TExpr::Column(c, _) => self.home[*c].expect("column loaded"),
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
            TExpr::Const(..) | TExpr::Param(..) | TExpr::Column(..) => {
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
        }
    }
}
