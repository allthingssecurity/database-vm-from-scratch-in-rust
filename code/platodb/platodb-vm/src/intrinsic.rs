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
//!
//! Chapter 17 adds the second intrinsic, `expand` (spec 9.3): all the
//! edges of one vertex, copied into a sorter. Its reference program is a
//! loop of its own, so its jumps may name instructions inside it.

use crate::op::{Arg, Instr, Op};
use crate::program::{Program, RegDecl, Type};

/// A label in a reference program that names one of its own
/// instructions (counted from its first), not one of the old program's.
const LOCAL: u32 = 1 << 31;

/// The scratch registers the reference programs use: two `bytes` for
/// any intrinsic (chapter 14), and for `expand` one more `bytes` and a
/// `bool` (chapter 17).
#[derive(Clone, Copy)]
struct Scratch {
    rv: u32,
    rk: u32,
    rp: u32,
    rb: u32,
}

/// The program with every intrinsic replaced by its reference program.
/// Jump targets move with the code; two scratch registers are added if
/// there is an intrinsic, two more if there is an `expand`. A program
/// without one comes back unchanged.
pub fn expand(p: &Program) -> Program {
    if !p.code.iter().any(|i| is_intrinsic(i.op)) {
        return p.clone();
    }
    let mut q = p.clone();
    let mut add = |ty| {
        q.regs.push(RegDecl { ty, param: false });
        q.regs.len() as u32 - 1
    };
    let (rv, rk) = (add(Type::Bytes), add(Type::Bytes));
    let (rp, rb) = if p.code.iter().any(|i| i.op == Op::Expand) {
        (add(Type::Bytes), add(Type::Bool))
    } else {
        (0, 0)
    };
    let s = Scratch { rv, rk, rp, rb };
    // Where each old instruction starts in the new code.
    let mut start = Vec::with_capacity(p.code.len() + 1);
    let mut n = 0u32;
    for ins in &p.code {
        start.push(n);
        n += reference(ins, s).len() as u32;
    }
    start.push(n);
    q.code.clear();
    for (i, ins) in p.code.iter().enumerate() {
        for mut r in reference(ins, s) {
            let mut slot = 0;
            for arg in r.op.args() {
                if *arg == Arg::Label {
                    let l = r.a[slot];
                    r.a[slot] = if l & LOCAL != 0 {
                        start[i] + (l & !LOCAL)
                    } else {
                        start[l as usize]
                    };
                }
                slot += if *arg == Arg::Regs { 2 } else { 1 };
            }
            q.code.push(r);
        }
    }
    q
}

pub fn is_intrinsic(op: Op) -> bool {
    matches!(op, Op::IndexSeek | Op::Expand)
}

/// The core instructions an instruction stands for: itself, unless it
/// is an intrinsic. Labels still name old instructions, or, with
/// `LOCAL`, the reference program's own.
fn reference(ins: &Instr, s: Scratch) -> Vec<Instr> {
    let i = |op, a| Instr { op, a };
    let Scratch { rv, rk, rp, rb } = s;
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
        // expand cs, ce, r (spec 9.3): every key of ce's keyspace that
        // starts with the key of r, with its value, put into sorter cs
        // in key order. The loop's jump back is a cursor step, so the
        // reference passes the verifier as any scan does (spec 10.6).
        Op::Expand => {
            let [cs, ce, r] = ins.a;
            let end = LOCAL | 9;
            vec![
                i(Op::Open, [cs, 0, 0]),
                i(Op::MakeKey, [rp, r, 1]),
                i(Op::SeekGe, [ce, rp, end]),
                i(Op::Key, [rk, ce, 0]), // 3: the loop
                i(Op::StartsWith, [rb, rk, rp]),
                i(Op::JumpIfNot, [rb, end, 0]),
                i(Op::Value, [rv, ce, 0]),
                i(Op::Put, [cs, rk, rv]),
                i(Op::Next, [ce, LOCAL | 3, 0]),
            ]
        }
        _ => vec![*ins],
    }
}
