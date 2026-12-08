//! `platodb asm`, `disasm` and `run`: chapter 9's virtual machine from
//! the command line. A program file is either platodb assembly (`.pasm`)
//! or bytecode (`.pbc`); `run` takes both. Chapter 11 adds `verify`, and
//! `store`, `call` and `programs` for programs kept in the database
//! file; `run` and `call` verify every program before it runs.

use crate::kv;
use platodb_format::Value;
use platodb_format::literal::parse_value;
use platodb_vm::verify::Back;
use platodb_vm::{Host, Program, Verified, assemble, disassemble, stored};
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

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

/// The command line's host (spec 13.2): the system clock and a seed from
/// the operating system's randomness, unless PLATODB_NOW (a timestamp
/// literal) and PLATODB_SEED (a number) fix them, which replays a run.
pub(crate) struct System {
    now: Option<i64>,
    seed: Option<u64>,
    fuel: u64,
}

/// Fuel for a run of the command line, unless PLATODB_FUEL says
/// otherwise: a hundred million instructions (spec 13.2.3).
const FUEL: u64 = 100_000_000;

impl System {
    pub(crate) fn from_env() -> Result<System, String> {
        let now = match std::env::var("PLATODB_NOW") {
            Ok(s) => match parse_value(&s)? {
                Value::Timestamp(t) => Some(t),
                _ => return Err(format!("PLATODB_NOW: not a timestamp: {s}")),
            },
            Err(_) => None,
        };
        let seed = match std::env::var("PLATODB_SEED") {
            Ok(s) => Some(
                s.parse::<u64>()
                    .map_err(|_| format!("PLATODB_SEED: not a number: {s}"))?,
            ),
            Err(_) => None,
        };
        let fuel = match std::env::var("PLATODB_FUEL") {
            Ok(s) => s
                .parse::<u64>()
                .map_err(|_| format!("PLATODB_FUEL: not a number: {s}"))?,
            Err(_) => FUEL,
        };
        Ok(System { now, seed, fuel })
    }
}

impl Host for System {
    fn now(&mut self) -> i64 {
        self.now.unwrap_or_else(|| {
            let t = SystemTime::now().duration_since(UNIX_EPOCH);
            t.map_or(0, |d| d.as_micros() as i64)
        })
    }

    fn seed(&mut self) -> u64 {
        // std seeds RandomState from the OS's random source; hashing
        // one byte with it gives a fresh 64-bit number per process.
        self.seed
            .unwrap_or_else(|| RandomState::new().hash_one(0u8))
    }

    fn fuel(&mut self) -> u64 {
        self.fuel
    }
}

/// What the verifier learned about a program's loops and bound, in one
/// line: `platodb verify` prints it.
fn facts(v: &Verified<'_>) -> String {
    let p = v.program();
    let mut out = kv::count(p.code.len() as u64, "instruction");
    if v.loops().is_empty() {
        out.push_str("; no loop");
    }
    for &(from, to, back) in v.loops() {
        out.push_str(&match back {
            Back::Cursor(c) => {
                let op = p.code[from].op.name();
                format!("; loop {to}..{from}: {op} c{c}")
            }
            Back::Count { reg, max } => {
                format!("; loop {to}..{from}: loop r{reg}, at most {max} times")
            }
        });
    }
    match v.bound() {
        Some(b) => format!("{out}; bound: {b} instructions"),
        None => format!("{out}; bound: none, fuel meters every run"),
    }
}

/// `verify PROGRAM...`: the verifier's verdict on each program. Exits
/// with an error if any is rejected.
pub fn verify(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("usage: platodb verify PROGRAM...".into());
    }
    let mut rejected = 0;
    for path in args {
        let p = platodb_vm::load(&read(path)?)
            .map_err(|e| format!("{path}: {e}"))?;
        match platodb_vm::verify(&p) {
            Ok(v) => println!("{path}: verified, {}", facts(&v)),
            Err(e) => {
                println!("{path}: {e}");
                rejected += 1;
            }
        }
    }
    match rejected {
        0 => Ok(()),
        n => Err(format!("{} rejected", kv::count(n, "program"))),
    }
}

fn args(rest: &[String]) -> Result<Vec<Value>, String> {
    rest.iter().map(|a| parse_value(a)).collect()
}

/// Runs `p` on the database `db`: verified, unless PLATODB_VERIFY=off
/// asks for chapter 9's run-time checks instead (an experiment, as the
/// JVM's -Xverify:none was). PLATODB_TRACE=vm prints every instruction,
/// PLATODB_TRACE=stats the counts of instructions and checks.
fn execute(db: &str, p: &Program, values: &[Value]) -> Result<(), String> {
    let trace = |what: &str| {
        std::env::var("PLATODB_TRACE")
            .is_ok_and(|v| v.split(',').any(|t| t == what))
    };
    let unverified = std::env::var("PLATODB_VERIFY").is_ok_and(|v| v == "off");
    let verified = if unverified {
        None
    } else {
        Some(platodb_vm::verify(p).map_err(|e| e.to_string())?)
    };
    let mut host = System::from_env()?;
    let mut pager = kv::open(db)?;
    let mut print = |row: &[Value]| {
        let s: Vec<String> = row.iter().map(Value::to_string).collect();
        println!("({})", s.join(", "));
    };
    let (vm, out) = (trace("vm"), &mut print);
    let stats = match &verified {
        Some(v) => platodb_vm::run(v, &mut pager, values, &mut host, vm, out),
        None => platodb_vm::run_unverified(
            p, &mut pager, values, &mut host, vm, out,
        ),
    }
    .map_err(|e| e.to_string())?;
    pager.close().map_err(|e| e.to_string())?;
    // Chapter 23: and how many of them compiled code ran, if any.
    let compiled = match stats.compiled {
        0 => String::new(),
        n => format!(
            ", {n} of them compiled (entered {})",
            kv::count(stats.entries, "time")
        ),
    };
    println!(
        "{}, {}, {}{compiled}",
        kv::count(stats.rows, "row"),
        kv::count(stats.changes, "change"),
        kv::count(stats.steps, "instruction")
    );
    if trace("stats") {
        let how = if unverified { "unverified" } else { "verified" };
        eprintln!(
            "stats: {how}, {}, {} ({} of the fuel)",
            kv::count(stats.steps, "instruction"),
            kv::count(stats.checks, "check"),
            stats.fuel_checks
        );
    }
    Ok(())
}

/// `run DB PROGRAM [ARG...]`: runs a program on a database. Each ARG is
/// a literal (`'Qa'`, `42`, `ts:1796169600000000`) for the next
/// parameter register.
pub fn run(args_: &[String]) -> Result<(), String> {
    let [db, prog, rest @ ..] = args_ else {
        return Err("usage: platodb run DB PROGRAM [ARG...]".into());
    };
    let p =
        platodb_vm::load(&read(prog)?).map_err(|e| format!("{prog}: {e}"))?;
    execute(db, &p, &args(rest)?)
}

/// `store DB PROGRAM...`: verifies each program and keeps it in the
/// database file under its name (spec 5.8).
pub fn store(args_: &[String]) -> Result<(), String> {
    let [db, progs @ ..] = args_ else {
        return Err("usage: platodb store DB PROGRAM...".into());
    };
    if progs.is_empty() {
        return Err("usage: platodb store DB PROGRAM...".into());
    }
    let mut pager = kv::open(db)?;
    for path in progs {
        let p = platodb_vm::load(&read(path)?)
            .map_err(|e| format!("{path}: {e}"))?;
        let v = platodb_vm::verify(&p).map_err(|e| format!("{path}: {e}"))?;
        let replaced =
            stored::store(&mut pager, &v).map_err(|e| e.to_string())?;
        println!(
            "{} {}: {} bytes, verified, {}",
            if replaced { "replaced" } else { "stored" },
            p.name,
            p.encode().len(),
            facts(&v)
        );
    }
    pager.close().map_err(|e| e.to_string())
}

/// `call DB NAME [ARG...]`: loads the stored program NAME, verifies it
/// again (the file may come from anyone) and runs it, as `run` does.
pub fn call(args_: &[String]) -> Result<(), String> {
    let [db, name, rest @ ..] = args_ else {
        return Err("usage: platodb call DB NAME [ARG...]".into());
    };
    let mut pager = kv::open(db)?;
    let bytes = stored::fetch(&mut pager, name).map_err(|e| e.to_string())?;
    pager.close().map_err(|e| e.to_string())?;
    let bytes = bytes.ok_or_else(|| format!("no stored program '{name}'"))?;
    let p = Program::decode(&bytes).map_err(|e| format!("{name}: {e}"))?;
    execute(db, &p, &args(rest)?)
}

/// `programs DB`: the stored programs, with their sizes in bytes.
pub fn programs(args_: &[String]) -> Result<(), String> {
    let [db] = args_ else {
        return Err("usage: platodb programs DB".into());
    };
    let mut pager = kv::open(db)?;
    let list = stored::list(&mut pager).map_err(|e| e.to_string())?;
    pager.close().map_err(|e| e.to_string())?;
    for (name, len) in &list {
        println!("{name}  {len} bytes");
    }
    println!("{}", kv::count(list.len() as u64, "stored program"));
    Ok(())
}

/// `debug plant DB NAME PROGRAM`: writes a program into the file's
/// stored programs without verifying it, as anyone who can write the
/// file could (chapter 11). `call` verifies it when it is loaded.
pub fn plant(args_: &[String]) -> Result<(), String> {
    let [db, name, path] = args_ else {
        return Err("usage: platodb debug plant FILE NAME PROGRAM".into());
    };
    let p =
        platodb_vm::load(&read(path)?).map_err(|e| format!("{path}: {e}"))?;
    let mut pager = kv::open(db)?;
    stored::put_raw(&mut pager, name, &p.encode())
        .map_err(|e| e.to_string())?;
    pager.close().map_err(|e| e.to_string())?;
    println!("planted {name}: {} bytes, not verified", p.encode().len());
    Ok(())
}
