//! Spec 7.5: disassembling a program and assembling the text again gives
//! the same bytes. And spec 6.7: the loader never panics, and whatever it
//! accepts has exactly one encoding, its own bytes.
use platodb_format::{Value, crc32c};
use platodb_vm::op::{Arg, Instr, OPS};
use platodb_vm::program::{CursorDecl, Mode, RegDecl, TYPES};
use platodb_vm::{Program, assemble, disassemble};
use std::collections::BTreeMap;
use std::path::Path;

/// SplitMix64: the same programs from the same seed on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Every check of spec 7.5 on one program.
fn round_trip(p: &Program) {
    let bytes = p.encode();
    let loaded = Program::decode(&bytes).expect("its own bytes load");
    assert_eq!(loaded.encode(), bytes);
    let text = disassemble(&loaded);
    let again = assemble(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert_eq!(again.encode(), bytes, "{text}");
    assert_eq!(disassemble(&again), text);
}

/// The chapters' programs and every conformance program.
fn known_sources() -> Vec<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for dir in [
        "../../ch09-bytecode",
        "../../ch10-semantics",
        "../conformance/vm",
    ] {
        let mut files: Vec<_> = std::fs::read_dir(base.join(dir))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "pasm"))
            .collect();
        files.sort();
        for f in files {
            let src = std::fs::read_to_string(f).unwrap();
            for part in src.split("\n.program").skip(1) {
                out.push(format!(".program{part}"));
            }
            if !src.contains("\n.program") {
                out.push(src);
            }
        }
    }
    out
}

#[test]
fn known_programs_round_trip() {
    let all = known_sources();
    for src in &all {
        round_trip(&assemble(src).unwrap_or_else(|e| panic!("{e}\n{src}")));
    }
    println!("{} hand-written programs round-trip", all.len());
}

const CHARS: &[char] =
    &['a', 'Z', ' ', '\'', ',', ';', '\\', '\n', '\0', 'é', '漢'];

fn value(r: &mut Rng) -> Value {
    match r.below(7) {
        0 => Value::Null,
        1 => Value::Bool(r.below(2) == 1),
        2 => {
            Value::Int([0, -1, i64::MIN, i64::MAX, r.next() as i64][r.below(5)])
        }
        3 => Value::Float(
            [0.0, -0.0, f64::NAN, f64::INFINITY, 0.1, 1e300, -2.5][r.below(7)],
        ),
        4 => Value::Text((0..r.below(6)).map(|_| CHARS[r.below(11)]).collect()),
        5 => Value::Bytes((0..r.below(5)).map(|_| r.next() as u8).collect()),
        _ => Value::Timestamp(r.next() as i64),
    }
}

/// A random program whose every operand is in range: what the loader
/// accepts, though most of it would make no sense to run.
fn random_program(r: &mut Rng) -> Program {
    let name: String = (0..1 + r.below(12))
        .map(|_| b"abz09_.-"[r.below(8)] as char)
        .collect();
    let regs: Vec<RegDecl> = (0..1 + r.below(20))
        .map(|_| RegDecl {
            ty: TYPES[r.below(6)].0,
            param: r.below(4) == 0,
        })
        .collect();
    let consts: Vec<Value> = (0..r.below(8)).map(|_| value(r)).collect();
    let cursors: Vec<CursorDecl> = (0..r.below(3))
        .map(|_| CursorDecl {
            keyspace: "kv".into(),
            mode: if r.below(2) == 0 {
                Mode::Read
            } else {
                Mode::Write
            },
        })
        .collect();
    let len = 1 + r.below(40);
    let mut code = Vec::new();
    while code.len() < len {
        let (op, _, _, args) = OPS[r.below(OPS.len())];
        let needs = |a: Arg| args.contains(&a);
        if (needs(Arg::Cur) && cursors.is_empty())
            || (needs(Arg::Const) && consts.is_empty())
        {
            continue;
        }
        let mut a = [0u32; 3];
        let mut slot = 0;
        for arg in args {
            let v = match arg {
                Arg::Reg => r.below(regs.len()),
                Arg::Cur => r.below(cursors.len()),
                Arg::Const => r.below(consts.len()),
                Arg::Label => r.below(len),
                Arg::Num => [0, 1, 4095, r.below(4096)][r.below(4)],
                Arg::Mode => r.below(2),
                Arg::Regs => {
                    let first = r.below(regs.len());
                    a[slot] = first as u32;
                    a[slot + 1] = (1 + r.below(regs.len() - first)) as u32;
                    slot += 2;
                    continue;
                }
            };
            a[slot] = v as u32;
            slot += 1;
        }
        code.push(Instr { op, a });
    }
    Program {
        name,
        consts,
        regs,
        cursors,
        code,
    }
}

#[test]
fn random_programs_round_trip() {
    let mut r = Rng(9);
    let n = 2000;
    let mut instructions = 0;
    for _ in 0..n {
        let p = random_program(&mut r);
        instructions += p.code.len();
        round_trip(&p);
    }
    println!("{n} random programs ({instructions} instructions) round-trip");
}

/// What part of the loader rejected a damaged file.
fn kind(what: &str) -> &'static str {
    let has = |w: &str| what.contains(w);
    if has("magic") {
        "magic"
    } else if has("version") || has("flags") {
        "version or flags"
    } else if has("opcode") {
        "unknown opcode"
    } else if has("out of range") || has("slot") {
        "operand out of range"
    } else if has("section") || has("unexpected bytes") || has("cut") {
        "section order or length"
    } else if has("varint") || has("row") || has("truncated") {
        "a number or a constant"
    } else {
        "a name, register or cursor declaration"
    }
}

/// Damaged `.pbc` files with a correct checksum, as an attacker (or a
/// bug) would write them: the loader rejects or accepts each, and what
/// it accepts encodes back to exactly the bytes it was given.
#[test]
fn damaged_programs() {
    // The chapter's three programs.
    let originals: Vec<Vec<u8>> = known_sources()
        .iter()
        .map(|s| assemble(s).unwrap())
        .filter(|p| ["scan", "insert", "rotate"].contains(&p.name.as_str()))
        .map(|p| p.encode())
        .collect();
    assert_eq!(originals.len(), 3);
    let mut r = Rng(11);
    let n = 10_000;
    let (mut loaded, mut unsealed) = (0, 0);
    let mut why: BTreeMap<String, u32> = BTreeMap::new();
    for i in 0..n {
        let orig = &originals[i % originals.len()];
        let mut body = orig[..orig.len() - 4].to_vec();
        match r.below(3) {
            0 => {
                let at = r.below(body.len());
                body[at] = r.next() as u8;
            }
            1 => body.truncate(r.below(body.len())),
            _ => body.insert(r.below(body.len() + 1), r.next() as u8),
        }
        let mut file = body.clone();
        file.extend_from_slice(&[0; 4]);
        // Without a matching checksum, nothing gets past the first check.
        if platodb_vm::Program::decode(&file).is_err() {
            unsealed += 1;
        }
        let crc = crc32c::checksum(&body);
        file.truncate(body.len());
        file.extend_from_slice(&crc.to_le_bytes());
        match Program::decode(&file) {
            Ok(p) => {
                loaded += 1;
                assert_eq!(p.encode(), file, "one encoding per program");
                round_trip(&p);
            }
            Err(e) => {
                *why.entry(kind(&e.what).to_string()).or_default() += 1;
            }
        }
    }
    println!(
        "{n} damaged programs: {unsealed} rejected by the checksum alone; \
         with the checksum fixed, {} rejected, {loaded} loaded",
        n - loaded
    );
    for (kind, count) in &why {
        println!("  {count:>5}  {kind}");
    }
}
