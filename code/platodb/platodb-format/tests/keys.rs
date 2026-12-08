//! The key encoding against its specification: byte-exact vectors, and
//! property tests that memcmp order equals value order (spec 3.2).
mod common;

use common::{Rng, cases};
use platodb_format::key::{self, Dir, decode, encode_dir, tuple_cmp};
use platodb_format::literal::{parse_hex, parse_key_part};
use platodb_format::value::{Value, canonical_float, fold_nocase};
use std::cmp::Ordering;

/// An encoded key and the tuple it came from.
type Keyed = (Vec<u8>, Vec<(Value, Dir)>);

const VECTORS: &str = include_str!("../../conformance/format/keys.txt");

#[test]
fn byte_exact_vectors() {
    let mut n = 0;
    for line in VECTORS.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (lhs, rhs) = line.split_once("=>").expect("a => line");
        let parts: Vec<(Value, Dir)> = lhs
            .split_whitespace()
            .map(|s| parse_key_part(s).expect("a literal"))
            .collect();
        let want = parse_hex(rhs).expect("hex");
        assert_eq!(encode_dir(&parts), want, "{line}");
        n += 1;
    }
    // 33 until chapter 16 added a document.
    assert_eq!(n, 34);
}

/// Floats come back canonical: the key cannot tell -0.0 from 0.0 or one
/// NaN from another (spec 3.2.3), so compare after canonicalising.
fn canonical(parts: &[(Value, Dir)]) -> Vec<(Value, Dir)> {
    parts
        .iter()
        .map(|(v, d)| match v {
            Value::Float(f) => (Value::Float(canonical_float(*f)), *d),
            v => (v.clone(), *d),
        })
        .collect()
}

fn same_bits(a: &[(Value, Dir)], b: &[(Value, Dir)]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((x, dx), (y, dy))| {
            dx == dy
                && x.type_name() == y.type_name()
                && match (x, y) {
                    (Value::Float(p), Value::Float(q)) => {
                        p.to_bits() == q.to_bits()
                    }
                    _ => x == y,
                }
        })
}

/// One random key layout ("schema"): a direction per component.
fn schema(r: &mut Rng) -> Vec<Dir> {
    let n = 1 + r.below(4) as usize;
    (0..n)
        .map(|_| if r.below(3) == 0 { Dir::Desc } else { Dir::Asc })
        .collect()
}

/// A tuple for the schema, sometimes shorter (a prefix, as range bounds
/// are), sometimes a copy of another with only the last part changed.
fn tuple(r: &mut Rng, dirs: &[Dir]) -> Vec<(Value, Dir)> {
    let n = 1 + r.below(dirs.len() as u64) as usize;
    dirs[..n].iter().map(|d| (common::value(r), *d)).collect()
}

/// Sorts keys by their bytes, then checks that each neighbour pair is in
/// value order too, and that equal bytes mean equal values. Two orders
/// that sort the same list the same way agree on every pair in it.
fn check_sorted(mut rows: Vec<Keyed>) {
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    for w in rows.windows(2) {
        let by_value = tuple_cmp(&w[0].1, &w[1].1);
        let by_bytes = w[0].0.cmp(&w[1].0);
        assert_eq!(by_value, by_bytes, "{:?} vs {:?}", w[0].1, w[1].1);
    }
}

#[test]
fn memcmp_order_is_value_order() {
    let mut r = Rng::new(3);
    let total = cases(200_000);
    let mut done = 0;
    while done < total {
        let dirs = schema(&mut r);
        let mut rows: Vec<Keyed> = Vec::new();
        for _ in 0..1000 {
            let mut t = tuple(&mut r, &dirs);
            if r.below(4) == 0
                && let Some((_, last)) = rows.last()
            {
                // A near neighbour: same prefix, new last component.
                t = last.clone();
                let i = t.len() - 1;
                t[i].0 = common::value(&mut r);
            }
            let k = encode_dir(&t);
            let back = decode(&k).expect("decodes");
            assert!(same_bits(&back, &canonical(&t)), "{t:?}");
            rows.push((k, t));
        }
        done += rows.len();
        check_sorted(rows);
    }
}

/// The `users` index of the social app: (city NOCASE or NULL, joined
/// DESC, name, id). A million keys with PLATODB_CASES=1000000.
#[test]
fn users_keys_sort_by_memcmp_as_by_value() {
    let mut r = Rng::new(42);
    let cities = ["Pune", "pune", "Berlin", "berlin", "Zürich", "_lab"];
    let n = cases(100_000);
    let mut rows = Vec::with_capacity(n);
    for id in 0..n as i64 {
        let city = match r.below(10) {
            0 => Value::Null,
            _ => Value::Text(fold_nocase(r.pick(&cities))),
        };
        // 2020-01-01 plus up to six years, in microseconds.
        let joined = 1_577_836_800_000_000 + r.below(189_302_400_000_000);
        let t = vec![
            (city, Dir::Asc),
            (Value::Timestamp(joined as i64), Dir::Desc),
            (Value::Text(common::text(&mut r)), Dir::Asc),
            (Value::Int(id), Dir::Asc),
        ];
        rows.push((encode_dir(&t), t));
    }
    check_sorted(rows);
    println!("{n} users keys: memcmp order = value order");
}

/// Every string over a small alphabet, in every pair, as the last key
/// component and with a component after it, in both directions.
fn exhaustive(enc: fn(&mut Vec<u8>, &[u8], Dir)) -> Option<String> {
    let alpha = [0x00u8, 0x01, b'a', 0xff];
    let mut strings: Vec<Vec<u8>> = vec![vec![]];
    for len in 1..=3 {
        let start = strings.len() - 4usize.pow(len - 1);
        for i in start..strings.len() {
            for &c in &alpha {
                let mut s = strings[i].clone();
                s.push(c);
                strings.push(s);
            }
        }
    }
    for a in &strings {
        for b in &strings {
            for dir in [Dir::Asc, Dir::Desc] {
                for tail in [false, true] {
                    let key = |s: &[u8]| {
                        let mut out = Vec::new();
                        enc(&mut out, s, dir);
                        if tail {
                            key::encode_value(&mut out, &Value::Null, dir);
                        }
                        out
                    };
                    let want =
                        if dir == Dir::Desc { b.cmp(a) } else { a.cmp(b) };
                    if key(a).cmp(&key(b)) != want {
                        return Some(format!(
                            "{dir:?}, tail {tail}: {a:02x?} vs {b:02x?}: \
                             {} vs {}",
                            key::hex(&key(a)),
                            key::hex(&key(b))
                        ));
                    }
                }
            }
        }
    }
    None
}

fn platodb_bytes(out: &mut Vec<u8>, s: &[u8], dir: Dir) {
    key::encode_value(out, &Value::Bytes(s.to_vec()), dir);
}

/// FoundationDB's tuple layer ends a byte string with a single 0x00.
/// Correct ascending; inverted for a descending column it is not.
fn fdb_bytes(out: &mut Vec<u8>, s: &[u8], dir: Dir) {
    let start = out.len();
    out.push(0x01);
    for &b in s {
        out.push(b);
        if b == 0 {
            out.push(0xff);
        }
    }
    out.push(0x00);
    if dir == Dir::Desc {
        for b in &mut out[start..] {
            *b = !*b;
        }
    }
}

#[test]
fn two_byte_terminator_survives_descending() {
    assert_eq!(exhaustive(platodb_bytes), None);
}

#[test]
fn single_terminator_breaks_descending() {
    let found = exhaustive(fdb_bytes).expect("a counterexample");
    println!("single 0x00 terminator: {found}");
    assert!(found.starts_with("Desc, tail false"));
}

#[test]
fn equal_values_have_equal_keys() {
    let zeros = [Value::Float(0.0), Value::Float(-0.0)];
    let nans = [
        Value::Float(f64::NAN),
        Value::Float(-f64::NAN),
        Value::Float(f64::from_bits(0x7ff0_0000_0000_0001)),
    ];
    for group in [&zeros[..], &nans[..]] {
        let k0 = key::encode(&group[..1]);
        for v in group {
            assert_eq!(key::encode(std::slice::from_ref(v)), k0);
        }
    }
    assert_eq!(
        key::encode(&[Value::Float(f64::INFINITY)])
            .cmp(&key::encode(&[Value::Float(f64::NAN)])),
        Ordering::Less
    );
}
