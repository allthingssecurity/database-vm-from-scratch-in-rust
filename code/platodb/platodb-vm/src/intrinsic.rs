//! Intrinsics (spec 9; chapter 14): instructions that do in one
//! dispatch what a short program of core instructions does. Each has a
//! reference program here, written in the core instructions, and the
//! rule is that the two cannot be told apart by a verified program:
//! the same rows, the same writes, the same errors (by SQLSTATE), the
//! same registers, except the scratch registers the reference uses
//! (spec 9.1). What may differ is the count of instructions, which is
//! the point.
//!
//! `expand` turns every intrinsic of a program into its reference, so
//! any program can be run both ways and the results compared: the
//! conformance suite and a test do that for every SQL case.

use crate::op::{Arg, Instr, Op};
use crate::program::{Program, RegDecl, Type};

/// The program with every intrinsic replaced by its reference program.
/// Jump targets move with the code; two scratch registers are added if
/// there is an intrinsic. A program without one comes back unchanged.
pub fn expand(p: &Program) -> Program {
    if !p.code.iter().any(|i| is_intrinsic(i.op)) {
        return p.clone();
    }
    let mut q = p.clone();
    let rv = q.regs.len() as u32;
    let rk = rv + 1;
    for _ in 0..2 {
        q.regs.push(RegDecl {
            ty: Type::Bytes,
            param: false,
        });
    }
    // Where each old instruction starts in the new code.
    let mut start = Vec::with_capacity(p.code.len() + 1);
    let mut n = 0u32;
    for ins in &p.code {
        start.push(n);
        n += reference(ins, rv, rk).len() as u32;
    }
    start.push(n);
    let at = |l: u32| start[l as usize];
    q.code.clear();
    for ins in &p.code {
        for mut r in reference(ins, rv, rk) {
            let mut slot = 0;
            for arg in r.op.args() {
                if *arg == Arg::Label {
                    r.a[slot] = at(r.a[slot]);
                }
                slot += if *arg == Arg::Regs { 2 } else { 1 };
            }
            q.code.push(r);
        }
    }
    q
}

pub fn is_intrinsic(op: Op) -> bool {
    op == Op::IndexSeek
}

/// The core instructions an instruction stands for: itself, unless it
/// is an intrinsic. Labels still name old instructions.
fn reference(ins: &Instr, rv: u32, rk: u32) -> Vec<Instr> {
    let i = |op, a| Instr { op, a };
    match ins.op {
        // index_seek ct, ci, L (spec 9.2): the index entry's value is a
        // row whose column 0 is the table's key.
        Op::IndexSeek => {
            let [ct, ci, l] = ins.a;
            vec![
                i(Op::Value, [rv, ci, 0]),
                i(Op::Column, [rk, rv, 0]),
                i(Op::JumpIfNull, [rk, l, 0]),
                i(Op::SeekEq, [ct, rk, l]),
            ]
        }
        _ => vec![*ins],
    }
}
