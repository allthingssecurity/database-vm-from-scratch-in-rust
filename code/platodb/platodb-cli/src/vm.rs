//! `platodb asm`, `disasm` and `run`: chapter 9's virtual machine from
//! the command line. A program file is either platodb assembly (`.pasm`)
//! or bytecode (`.pbc`); `run` takes both.

use crate::kv;
use platodb_format::Value;
use platodb_format::literal::parse_value;
use platodb_vm::{Program, assemble, disassemble};
use std::path::Path;

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

/// `asm FILE.pasm [OUT.pbc]`: assembles; OUT defaults to FILE.pbc.
pub fn asm(args: &[String]) -> Result<(), String> {
    let (src, out) = match args {
        [src] => (src, Path::new(src).with_extension("pbc")),
        [src, out] => (src, Path::new(out).to_path_buf()),
        _ => return Err("usage: platodb asm FILE.pasm [OUT.pbc]".into()),
    };
    let text = String::from_utf8(read(src)?)
        .map_err(|_| format!("{src}: not UTF-8"))?;
    let p =
        assemble(&text).map_err(|e| format!("{src}:{}: {}", e.line, e.what))?;
    let bytes = p.encode();
    std::fs::write(&out, &bytes)
        .map_err(|e| format!("{}: {e}", out.display()))?;
    println!(
        "{}: {} bytes; {}, {}, {}, {}",
        out.display(),
        bytes.len(),
        kv::count(p.code.len() as u64, "instruction"),
        kv::count(p.regs.len() as u64, "register"),
        kv::count(p.consts.len() as u64, "constant"),
        kv::count(p.cursors.len() as u64, "cursor"),
    );
    Ok(())
}

/// `disasm FILE.pbc`: the program as assembly, which `asm` turns back
/// into the same bytes.
pub fn disasm(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: platodb disasm FILE.pbc".into());
    };
    let p =
        Program::decode(&read(path)?).map_err(|e| format!("{path}: {e}"))?;
    print!("{}", disassemble(&p));
    Ok(())
}

/// `run DB PROGRAM [ARG...]`: runs a program on a database. Each ARG is
/// a literal (`'Qa'`, `42`, `ts:1796169600000000`) for the next
/// parameter register. PLATODB_TRACE=vm prints every instruction.
pub fn run(args: &[String]) -> Result<(), String> {
    let [db, prog, rest @ ..] = args else {
        return Err("usage: platodb run DB PROGRAM [ARG...]".into());
    };
    let p =
        platodb_vm::load(&read(prog)?).map_err(|e| format!("{prog}: {e}"))?;
    let values: Vec<Value> = rest
        .iter()
        .map(|a| parse_value(a))
        .collect::<Result<_, _>>()?;
    let trace = std::env::var("PLATODB_TRACE")
        .is_ok_and(|v| v.split(',').any(|t| t == "vm"));
    let mut pager = kv::open(db)?;
    let mut print = |row: &[Value]| {
        let s: Vec<String> = row.iter().map(Value::to_string).collect();
        println!("({})", s.join(", "));
    };
    let stats = platodb_vm::run(&p, &mut pager, &values, trace, &mut print)
        .map_err(|e| e.to_string())?;
    pager.close().map_err(|e| e.to_string())?;
    println!(
        "{}, {}, {}",
        kv::count(stats.rows, "row"),
        kv::count(stats.changes, "change"),
        kv::count(stats.steps, "instruction")
    );
    Ok(())
}
