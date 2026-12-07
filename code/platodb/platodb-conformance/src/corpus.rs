//! Programs made by the dozen, the same on every build: random programs
//! whose operands are all in range, and damaged copies of real ones with
//! their checksum made right again, as an attacker would. Chapter 9's
//! round-trip test used them for the loader; chapter 11 hands them to
//! the verifier.

use platodb_format::{Value, crc32c};
use platodb_vm::Program;
use platodb_vm::op::{Arg, Instr, OPS};
use platodb_vm::program::{CursorDecl, Mode, RegDecl, TYPES};

/// SplitMix64: the same programs from the same seed on every machine.
pub struct Rng(pub u64);

impl Rng {
    // Named as in the reference C code; this is no Iterator.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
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
pub fn random_program(r: &mut Rng) -> Program {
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
        results: Vec::new(),
    }
}

/// `n` damaged copies of `originals`, taken in turn: one byte changed,
/// the file cut short, or a byte inserted. Each comes twice: as damaged,
/// with a checksum of zeros, and with the checksum computed again.
pub fn damaged(
    originals: &[Vec<u8>],
    n: usize,
    seed: u64,
) -> Vec<[Vec<u8>; 2]> {
    let mut r = Rng(seed);
    (0..n)
        .map(|i| {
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
            let mut unsealed = body.clone();
            unsealed.extend_from_slice(&[0; 4]);
            let crc = crc32c::checksum(&body);
            body.extend_from_slice(&crc.to_le_bytes());
            [unsealed, body]
        })
        .collect()
}
