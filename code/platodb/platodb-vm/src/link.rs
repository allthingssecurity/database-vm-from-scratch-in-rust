//! Linking (chapter 18, spec 13.4.7): the programs of several requests,
//! from any front ends, made into one program that runs them in order in
//! one transaction. A SQL INSERT, a key-value `put` and another INSERT
//! each compile to a program with its own `begin` and `halt`; linked,
//! they share one `begin`, one register file, one set of cursors and one
//! constant pool, and the last `halt` commits them all or, if any part
//! fails, nothing at all.
//!
//! Nothing here knows a front end. Each part's registers, cursors and
//! constants move up past the parts before it, its jumps move with its
//! code, its `begin` goes (the linked program's first instruction begins
//! for everyone), and its `halt` becomes a jump to the next part. The
//! result is an ordinary program: the verifier checks it as a whole, as
//! it would check one written by hand.

use crate::op::{Arg, Instr, Op};
use crate::program::{Mode, Program};

/// The program that runs `parts` in order in one transaction, or why
/// they cannot be linked: a part that ends its own transaction
/// (`commit`, `rollback`), or parts that return rows of different
/// shapes.
pub fn link(name: &str, parts: &[Program]) -> Result<Program, String> {
    if parts.is_empty() {
        return Err("a transaction needs at least one request".into());
    }
    let mut write = false;
    for (n, p) in parts.iter().enumerate() {
        for ins in &p.code {
            match ins.op {
                Op::Commit | Op::Rollback => {
                    return Err(format!(
                        "request {} ends its own transaction ({}): it \
                         cannot be part of another",
                        n + 1,
                        ins.op.name()
                    ));
                }
                Op::Begin if ins.a[0] == Mode::Write as u32 => write = true,
                _ => {}
            }
        }
        write |= p.cursors.iter().any(|c| c.mode == Mode::Write);
    }
    // Rows: every part that emits says what it emits, the same columns;
    // then the linked program says so too (spec 6.6).
    let emits = |p: &Program| p.code.iter().any(|i| i.op == Op::Emit);
    let mut results = None;
    for (n, p) in parts.iter().enumerate().filter(|(_, p)| emits(p)) {
        match &results {
            None => results = Some(p.results.clone()),
            Some(r) if *r == p.results => {}
            Some(_) => {
                return Err(format!(
                    "request {} returns other columns than the requests \
                     before it",
                    n + 1
                ));
            }
        }
    }
    let mut out = Program {
        name: name.into(),
        consts: Vec::new(),
        regs: Vec::new(),
        cursors: Vec::new(),
        code: vec![Instr {
            op: Op::Begin,
            a: [if write { Mode::Write } else { Mode::Read } as u32, 0, 0],
        }],
        results: results.unwrap_or_default(),
    };
    for (n, p) in parts.iter().enumerate() {
        let last = n + 1 == parts.len();
        let (kr, kc, kk) = (
            out.regs.len() as u32,
            out.cursors.len() as u32,
            out.consts.len() as u32,
        );
        // Where each old instruction lands. A `begin` goes, and so does
        // a `halt` that ends the part (the next part follows it); each
        // lands where the instruction after it does, and the end of the
        // part is the start of the next one.
        let n_code = p.code.len();
        let dropped = |k: usize, op: Op| {
            op == Op::Begin || (op == Op::Halt && !last && k + 1 == n_code)
        };
        let base = out.code.len() as u32;
        let mut at = Vec::with_capacity(n_code + 1);
        let mut kept = 0u32;
        for (k, ins) in p.code.iter().enumerate() {
            at.push(base + kept);
            if !dropped(k, ins.op) {
                kept += 1;
            }
        }
        let end = base + kept;
        at.push(end);
        for (k, ins) in p.code.iter().enumerate() {
            let mut i = *ins;
            match i.op {
                op if dropped(k, op) => continue,
                Op::Halt if !last => {
                    i = Instr {
                        op: Op::Jump,
                        a: [end, 0, 0],
                    };
                    out.code.push(i);
                    continue;
                }
                _ => {}
            }
            let mut slot = 0;
            for arg in i.op.args() {
                match arg {
                    Arg::Reg | Arg::Regs => i.a[slot] += kr,
                    Arg::Cur => i.a[slot] += kc,
                    Arg::Const => i.a[slot] += kk,
                    Arg::Label => {
                        i.a[slot] =
                            *at.get(i.a[slot] as usize).ok_or_else(|| {
                                format!(
                                    "request {}: a jump past its end",
                                    n + 1
                                )
                            })?
                    }
                    Arg::Num | Arg::Mode => {}
                }
                slot += if *arg == Arg::Regs { 2 } else { 1 };
            }
            out.code.push(i);
        }
        out.regs.extend(p.regs.iter().copied());
        // Chapter 23: a group table names registers, which move too.
        for c in &p.cursors {
            let mut c = c.clone();
            if c.mode == Mode::Group {
                let run = crate::group::parse_run(&c.keyspace, p.regs.len())?;
                let names: Vec<String> = run
                    .iter()
                    .map(|r| format!("r{}", r + kr as usize))
                    .collect();
                c.keyspace = names.join(" ");
            }
            out.cursors.push(c);
        }
        out.consts.extend(p.consts.iter().cloned());
    }
    Ok(out)
}
