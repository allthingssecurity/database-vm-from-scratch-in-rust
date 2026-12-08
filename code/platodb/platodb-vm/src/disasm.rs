//! The disassembler: a `Program` back to platodb assembly (spec 7.5).
//! Its output is valid input for the assembler, and assembling it gives
//! the same bytes again. Jump targets get labels named after their
//! instruction index (`L5`), and every line ends with its index, the
//! address column of SQLite's EXPLAIN.

use crate::op::{Arg, Instr};
use crate::program::{Mode, Program};
use std::fmt::Write;

pub fn disassemble(p: &Program) -> String {
    let mut out = format!(".program {}\n", p.name);
    for (i, r) in p.regs.iter().enumerate() {
        let d = if r.param { ".param" } else { ".reg" };
        let _ = writeln!(out, "{d} r{i} {}", r.ty.name());
    }
    for (i, v) in p.consts.iter().enumerate() {
        let _ = writeln!(out, ".const k{i} {v}");
    }
    for (i, c) in p.cursors.iter().enumerate() {
        let _ = match c.mode {
            Mode::Sort if c.keyspace.is_empty() => {
                writeln!(out, ".sorter c{i}")
            }
            // Chapter 23: a top-N sorter, and a group table.
            Mode::Sort => writeln!(out, ".sorter c{i} {}", c.keyspace),
            Mode::Group => writeln!(out, ".group c{i} {}", c.keyspace),
            Mode::Hash => writeln!(out, ".hash c{i}"),
            Mode::Items => writeln!(
                out,
                ".items c{i} {}",
                platodb_format::Value::Text(c.keyspace.clone())
            ),
            m => writeln!(out, ".cursor c{i} {} {}", c.keyspace, m.name()),
        };
    }
    for r in &p.results {
        let _ =
            writeln!(out, ".result {} {}", result_name(&r.name), r.ty.name());
    }
    out.push('\n');
    let mut target = vec![false; p.code.len()];
    for ins in &p.code {
        if let Some(t) = label_of(ins).and_then(|l| target.get_mut(l)) {
            *t = true;
        }
    }
    for (i, ins) in p.code.iter().enumerate() {
        let label = if target[i] {
            format!("L{i}:")
        } else {
            String::new()
        };
        let text = instr_text(ins);
        let _ = writeln!(out, "{label:<7} {text:<28} ; {i}");
    }
    out
}

/// A result's name as `.result` writes it: a plain word as it is,
/// anything else as a quoted text literal.
fn result_name(n: &str) -> String {
    let mut b = n.bytes();
    let word = b
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_');
    if word {
        n.to_string()
    } else {
        platodb_format::Value::Text(n.into()).to_string()
    }
}

/// One instruction as assembly: `seek_ge c0, r3, L16`.
pub fn instr_text(ins: &Instr) -> String {
    let mut parts = Vec::new();
    let mut slot = 0;
    for arg in ins.op.args() {
        let v = ins.a[slot];
        slot += 1;
        parts.push(match arg {
            Arg::Reg => format!("r{v}"),
            Arg::Regs => {
                let count = ins.a[slot];
                slot += 1;
                format!("r{v}..r{}", v + count.saturating_sub(1))
            }
            Arg::Cur => format!("c{v}"),
            Arg::Const => format!("k{v}"),
            Arg::Label => format!("L{v}"),
            Arg::Num => format!("{v}"),
            Arg::Mode => if v == 0 { "read" } else { "write" }.to_string(),
        });
    }
    if parts.is_empty() {
        ins.op.name().to_string()
    } else {
        format!("{} {}", ins.op.name(), parts.join(", "))
    }
}

/// The instruction an instruction may jump to, if any.
pub fn label_of(ins: &Instr) -> Option<usize> {
    let mut slot = 0;
    for arg in ins.op.args() {
        if *arg == Arg::Label {
            return Some(ins.a[slot] as usize);
        }
        slot += if *arg == Arg::Regs { 2 } else { 1 };
    }
    None
}
