//! Differential testing of the JIT (chapter 23): random programs, each
//! run by the interpreter and by compiled code from its first
//! instruction, compared on everything a run shows: its rows, its error
//! (SQLSTATE, message and instruction), and its counts. The programs
//! mix what compiled code runs (arithmetic on every edge value of ints
//! and floats, comparisons, three-valued logic, casts, jumps, a counted
//! loop) with instructions it hands back (`make_key`, `length`, `emit`),
//! and each gets a random fuel, so that many runs stop in the middle of
//! a block.

use crate::engine;
use platodb_format::Value;
use platodb_store::{MemVfs, Options, Pager};
use platodb_vm::interp::Stats;
use platodb_vm::jit::Tier;
use platodb_vm::{Fixed, Program, Run, assemble, verify};
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;

/// SplitMix64 again (spec 13.2.2): the same programs from the same seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        platodb_vm::host::splitmix64(&mut self.0)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }
}

const INTS: &[&str] = &[
    "0",
    "1",
    "-1",
    "2",
    "7",
    "-3",
    "1000",
    "3037000499",
    "3037000500",
    "9223372036854775807",
    "-9223372036854775808",
    "-9223372036854775807",
    "NULL",
];
const FLOATS: &[&str] = &[
    "0.0", "-0.0", "1.5", "-2.25", "0.1", "3.0", "1e308", "-1e308", "1e-308",
    "5e-324", "inf", "-inf", "nan", "NULL",
];
const BOOLS: &[&str] = &["true", "false", "NULL"];

// The registers: r0-r3 int, r4-r7 float, r8-r10 bool, r11 timestamp,
// r12 the loop's counter, r13 bytes, r14 text.
const INT: [u32; 4] = [0, 1, 2, 3];
const FLOAT: [u32; 4] = [4, 5, 6, 7];
const BOOL: [u32; 3] = [8, 9, 10];

/// One random program in platodb assembly: loads, then a counted loop
/// around `n` random instructions, then every register emitted.
pub fn program(rng: &mut Rng, n: usize) -> String {
    let mut s = String::from(".program random\n");
    let types = [
        "int",
        "int",
        "int",
        "int",
        "float",
        "float",
        "float",
        "float",
        "bool",
        "bool",
        "bool",
        "timestamp",
        "int",
        "bytes",
        "text",
    ];
    for (r, t) in types.iter().enumerate() {
        let _ = writeln!(s, ".reg r{r} {t}");
    }
    for r in INT {
        let _ = writeln!(s, "        load r{r}, {}", rng.pick(INTS));
    }
    for r in FLOAT {
        let _ = writeln!(s, "        load r{r}, {}", rng.pick(FLOATS));
    }
    for r in BOOL {
        let _ = writeln!(s, "        load r{r}, {}", rng.pick(BOOLS));
    }
    s.push_str("        load r11, ts:1796169600000000\n");
    s.push_str("        load r14, 'abc'\n");
    let _ = writeln!(s, "        load r12, {}", rng.below(4));
    s.push_str("top:    nop\n");
    for i in 0..n {
        let _ = write!(s, "L{i}:     ");
        s.push_str(&instruction(rng, i, n));
        s.push('\n');
    }
    let _ = writeln!(s, "L{n}:     loop r12, top");
    s.push_str("        emit r0..r11\n        halt\n");
    s
}

fn reg(rng: &mut Rng, of: &[u32]) -> u32 {
    *rng.pick(of)
}

fn instruction(rng: &mut Rng, i: usize, n: usize) -> String {
    let label = |rng: &mut Rng| {
        format!("L{}", i + 1 + rng.below((n - i) as u64) as usize)
    };
    match rng.below(20) {
        0..=4 => {
            let op = rng.pick(&["add", "sub", "mul", "div", "rem"]);
            let (a, b, c) = (reg(rng, &INT), reg(rng, &INT), reg(rng, &INT));
            format!("{op} r{a}, r{b}, r{c}")
        }
        5..=8 => {
            let op = rng.pick(&["add", "sub", "mul", "div"]);
            let f = &FLOAT;
            let (a, b, c) = (reg(rng, f), reg(rng, f), reg(rng, f));
            format!("{op} r{a}, r{b}, r{c}")
        }
        9 => {
            let (x, y) = (reg(rng, &INT), reg(rng, &FLOAT));
            match rng.below(4) {
                0 => format!("cast r{y}, r{x}"),
                1 => format!("cast r{x}, r{y}"),
                2 => format!("neg r{x}, r{}", reg(rng, &INT)),
                _ => format!("neg r{y}, r{}", reg(rng, &FLOAT)),
            }
        }
        10 | 11 => {
            let op =
                rng.pick(&["eq", "ne", "lt", "le", "gt", "ge", "is_distinct"]);
            let set: &[u32] = match rng.below(4) {
                0 => &INT,
                1 => &FLOAT,
                2 => &BOOL,
                // mixed types: handed back to the interpreter
                _ => &[0, 4, 8, 11],
            };
            let (b, c) = (reg(rng, set), reg(rng, set));
            format!("{op} r{}, r{b}, r{c}", reg(rng, &BOOL))
        }
        12 => {
            let op = rng.pick(&["and", "or", "not"]);
            let (a, b, c) = (reg(rng, &BOOL), reg(rng, &BOOL), reg(rng, &BOOL));
            if *op == "not" {
                format!("not r{a}, r{b}")
            } else {
                format!("{op} r{a}, r{b}, r{c}")
            }
        }
        13 => {
            let set: &[u32] = match rng.below(3) {
                0 => &INT,
                1 => &FLOAT,
                _ => &BOOL,
            };
            format!("move r{}, r{}", reg(rng, set), reg(rng, set))
        }
        14 => match rng.below(3) {
            0 => format!("load r{}, {}", reg(rng, &INT), rng.pick(INTS)),
            1 => format!("load r{}, {}", reg(rng, &FLOAT), rng.pick(FLOATS)),
            _ => format!("load r{}, {}", reg(rng, &BOOL), rng.pick(BOOLS)),
        },
        15 | 16 => {
            let op = rng.pick(&["jump_if", "jump_if_not", "jump_if_null"]);
            let r = if *op == "jump_if_null" {
                reg(rng, &[0, 4, 8])
            } else {
                reg(rng, &BOOL)
            };
            format!("{op} r{r}, {}", label(rng))
        }
        // A plain jump would leave dead code, which the verifier's rule
        // of one way into a loop refuses (spec 10.6): jump on NULL.
        17 => format!("jump_if_null r{}, {}", reg(rng, &BOOL), label(rng)),
        // Handed back: a key made of words, the length of a text.
        18 => format!("make_key r13, r{}..r{}", reg(rng, &INT), 3),
        _ => format!("length r{}, r14", reg(rng, &INT)),
    }
}

/// What a run printed and counted.
#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub rows: Vec<Vec<Value>>,
    pub error: Option<String>,
    pub stats: Stats,
}

/// Runs `p` with `fuel`, interpreted (`after` None) or compiled from its
/// first instruction (`Some(0)`), on an empty database in memory.
pub fn run(p: &Program, fuel: u64, after: Option<u64>) -> Outcome {
    let v = verify(p).expect("a verified program");
    let vfs = MemVfs::new();
    let path = Path::new("diff.db");
    let mut pager = Pager::create(&vfs, path, Options::default()).unwrap();
    let mut host = Fixed {
        now: 0,
        seed: 1,
        fuel,
    };
    let mut o = Outcome {
        rows: Vec::new(),
        error: None,
        stats: Stats::default(),
    };
    match Run::new(&v, &[], &mut host) {
        Err(e) => o.error = Some(e.to_string()),
        Ok(mut r) => {
            let tier = after.map(|after| Tier {
                engine: engine().expect("wasmtime"),
                after,
            });
            r.set_tier(tier, Arc::default());
            loop {
                match r.resume(p, &mut pager, &mut host, false) {
                    Ok(Some(row)) => o.rows.push(row),
                    Ok(None) => break,
                    Err(e) => {
                        o.error = Some(e.to_string());
                        break;
                    }
                }
            }
            o.stats = r.stats();
        }
    }
    o
}

/// The counts of a compiled run that must be the interpreter's: all but
/// its entries, its compiled instructions and its checks of the fuel.
pub fn comparable(s: &Stats) -> Stats {
    Stats {
        compiled: 0,
        entries: 0,
        checks: 0,
        fuel_checks: 0,
        ..*s
    }
}

/// The tally of a differential run.
#[derive(Debug, Default)]
pub struct Tally {
    pub programs: u64,
    pub rejected: u64,
    pub same: u64,
    pub errors: u64,
    pub out_of_fuel: u64,
    pub instructions: u64,
    pub compiled: u64,
    pub entries: u64,
    /// The first program whose two runs differed, with both outcomes.
    pub differs: Option<String>,
}

/// `count` random programs from `seed`, each run both ways.
pub fn differential(seed: u64, count: u64) -> Tally {
    let mut rng = Rng::new(seed);
    let mut t = Tally::default();
    for _ in 0..count {
        let n = 1 + rng.below(30) as usize;
        let text = program(&mut rng, n);
        let fuel = match rng.below(3) {
            0 => 10 + rng.below(150),
            _ => 100_000,
        };
        t.programs += 1;
        let p = assemble(&text).expect("the generator writes assembly");
        if verify(&p).is_err() {
            t.rejected += 1;
            continue;
        }
        let i = run(&p, fuel, None);
        let c = run(&p, fuel, Some(0));
        let same = i.rows == c.rows
            && i.error == c.error
            && comparable(&i.stats) == comparable(&c.stats);
        if !same {
            if t.differs.is_none() {
                t.differs = Some(format!(
                    "{text}fuel {fuel}\ninterpreted: {i:?}\ncompiled: {c:?}"
                ));
            }
            continue;
        }
        t.same += 1;
        if let Some(e) = &i.error {
            t.errors += 1;
            if e.contains("54000") {
                t.out_of_fuel += 1;
            }
        }
        t.instructions += c.stats.steps;
        t.compiled += c.stats.compiled;
        t.entries += c.stats.entries;
    }
    t
}
