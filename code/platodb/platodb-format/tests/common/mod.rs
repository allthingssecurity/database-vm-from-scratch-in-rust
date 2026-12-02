//! A small deterministic random generator for the property tests: the
//! same seed gives the same cases on every OS and every run, so a failure
//! can be replayed. (SplitMix64, Steele, Lea and Flood, OOPSLA 2014.)
#![allow(dead_code)]

use platodb_format::Value;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in 0..n.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

/// How many cases the big property tests run: PLATODB_CASES, or the
/// given default (kept small so that `cargo test` takes seconds).
pub fn cases(default: usize) -> usize {
    std::env::var("PLATODB_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

/// Strings made of the characters where encodings go wrong: NUL, 0x01,
/// a letter in both cases, '_', a two-byte and a four-byte character,
/// DEL.
pub fn text(r: &mut Rng) -> String {
    const ALPHA: [&str; 8] =
        ["\0", "\u{1}", "a", "A", "_", "é", "\u{10ffff}", "\u{7f}"];
    let n = r.below(5);
    (0..n).map(|_| *r.pick(&ALPHA)).collect()
}

pub fn bytes(r: &mut Rng) -> Vec<u8> {
    let n = r.below(5);
    (0..n)
        .map(|_| *r.pick(&[0x00, 0x01, 0x61, 0xfe, 0xff]))
        .collect()
}

pub fn int(r: &mut Rng) -> i64 {
    match r.below(4) {
        0 => *r.pick(&[0, 1, -1, 255, 256, -255, -256, i64::MIN, i64::MAX]),
        1 => r.below(600) as i64 - 300,
        2 => (r.next() >> r.below(64)) as i64,
        _ => r.next() as i64,
    }
}

pub fn float(r: &mut Rng) -> f64 {
    match r.below(3) {
        0 => *r.pick(&[
            0.0,
            -0.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MIN_POSITIVE,
            -f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::MAX,
            1.0,
            -1.0,
        ]),
        // Any bit pattern: NaNs with every sign and payload, subnormals.
        1 => f64::from_bits(r.next()),
        _ => (r.below(2001) as f64 - 1000.0) / 8.0,
    }
}

pub fn value(r: &mut Rng) -> Value {
    match r.below(8) {
        0 => Value::Null,
        1 => Value::Bool(r.below(2) == 1),
        2 => Value::Int(int(r)),
        3 => Value::Float(float(r)),
        4 | 5 => Value::Text(text(r)),
        6 => Value::Bytes(bytes(r)),
        _ => Value::Timestamp(int(r)),
    }
}
