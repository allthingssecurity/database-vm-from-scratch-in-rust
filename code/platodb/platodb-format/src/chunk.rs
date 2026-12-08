//! Column chunks (spec 3.4, chapter 19): the values of one column for a
//! group of rows, stored together and compressed. Five encodings; the
//! writer tries each one that applies and keeps the smallest.
//!
//! ```text
//! chunk  = enc:u8  rows:varint  nulls:varint  [valid]  body
//! valid  = ceil(rows / 8) bytes, only if nulls > 0: bit i (LSB first)
//!          set when row i has a value, Arrow's validity bitmap
//! body, for the n = rows - nulls values that are not NULL, in order:
//!   0 plain       len:varint row         the values as one row (3.1)
//!   1 dictionary  len:varint row  w:u8  codes
//!                 row: the distinct values, in order of first use;
//!                 codes: n numbers of w bits, each an entry's place
//!   2 run-length  len:varint row  lengths
//!                 row: one value per run; lengths: one varint per run
//!   3 frame of    tag:u8  base:zigzag  w:u8  n numbers of w bits
//!     reference   value = base + number; tag 3 int, 7 timestamp
//!   4 delta       tag:u8  first:zigzag  base:zigzag  w:u8
//!                 n - 1 numbers of w bits: value(i) = value(i - 1) +
//!                 base + number(i)
//! ```
//!
//! Bit-packing: numbers of w bits (0 to 64) one after another, lowest
//! bit first, in ceil(count * w / 8) bytes. A chunk of 1,024 user ids
//! between 4,000 and 4,400 takes 9 bits a value in frame of reference:
//! 1,152 bytes where the row encoding takes about 3,000.
//!
//! Decoding never trusts the bytes: every count, width and length is
//! checked, and a damaged chunk is a `FormatError`, never a panic.

use crate::row::{T_INT, T_TIMESTAMP};
use crate::value::Value;
use crate::{FormatError, row, varint};
use std::collections::HashMap;

pub const PLAIN: u8 = 0;
pub const DICTIONARY: u8 = 1;
pub const RUN_LENGTH: u8 = 2;
pub const FRAME: u8 = 3;
pub const DELTA: u8 = 4;

/// The encodings' names, by number, as `platodb columns` prints them.
pub const NAMES: [&str; 5] =
    ["plain", "dictionary", "run-length", "frame", "delta"];

/// Spec 3.5: a chunk holds at most this many rows (a row holds at most
/// 4,096 values, and a plain chunk is one row).
pub const MAX_ROWS: usize = 4096;

/// A chunk, decoded: one value per row, NULL included. A dictionary or
/// run-length chunk stays coded, so that a filter can test each
/// distinct value once instead of once per row.
#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    Values(Vec<Value>),
    /// Row i holds `dict[codes[i]]` (NULL rows point at a NULL entry).
    Coded {
        dict: Vec<Value>,
        codes: Vec<u32>,
    },
}

impl Data {
    pub fn len(&self) -> usize {
        match self {
            Data::Values(v) => v.len(),
            Data::Coded { codes, .. } => codes.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Row i's value.
    pub fn get(&self, i: usize) -> &Value {
        match self {
            Data::Values(v) => &v[i],
            Data::Coded { dict, codes } => &dict[codes[i] as usize],
        }
    }

    /// Every row's value, in order.
    pub fn values(&self) -> Vec<Value> {
        (0..self.len()).map(|i| self.get(i).clone()).collect()
    }
}

/// A decoded chunk and the encoding it was stored with.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub encoding: u8,
    pub data: Data,
}

fn bad(what: &'static str, offset: usize) -> FormatError {
    FormatError::BadChunk { what, offset }
}

/// Bits needed for `v`: 0 for 0.
pub fn width(v: u64) -> u8 {
    (64 - v.leading_zeros()) as u8
}

/// Numbers of `w` bits each, lowest bit first (spec 3.4).
pub fn pack(out: &mut Vec<u8>, nums: &[u64], w: u8) {
    let w = w as u32;
    // Bits wait in `acc` until a whole byte is there.
    let (mut acc, mut have) = (0u128, 0u32);
    for &n in nums {
        let n = if w == 64 { n } else { n & ((1u64 << w) - 1) };
        acc |= (n as u128) << have;
        have += w;
        while have >= 8 {
            out.push(acc as u8);
            acc >>= 8;
            have -= 8;
        }
    }
    if have > 0 {
        out.push(acc as u8);
    }
}

/// `count` numbers of `w` bits from `buf[*pos..]`.
pub fn unpack(
    buf: &[u8],
    pos: &mut usize,
    count: usize,
    w: u8,
) -> Result<Vec<u64>, FormatError> {
    if w > 64 {
        return Err(bad("bit width over 64", *pos));
    }
    let len = (count * w as usize).div_ceil(8);
    let at = *pos;
    let b = take(buf, pos, len, "packed numbers")?;
    let w = w as u32;
    let mask = if w == 64 { u64::MAX } else { (1u64 << w) - 1 };
    let mut out = Vec::with_capacity(count);
    let (mut acc, mut have, mut next) = (0u128, 0u32, 0usize);
    for _ in 0..count {
        while have < w {
            acc |= (b[next] as u128) << have;
            next += 1;
            have += 8;
        }
        out.push(acc as u64 & mask);
        acc >>= w;
        have -= w;
    }
    // The bits after the last number are zero: one encoding per chunk.
    if acc != 0 {
        return Err(bad("bits set after the last number", at + len - 1));
    }
    Ok(out)
}

fn take<'a>(
    buf: &'a [u8],
    pos: &mut usize,
    n: usize,
    what: &'static str,
) -> Result<&'a [u8], FormatError> {
    let end = pos
        .checked_add(n)
        .filter(|&e| e <= buf.len())
        .ok_or(FormatError::Truncated { what, offset: *pos })?;
    let s = &buf[*pos..end];
    *pos = end;
    Ok(s)
}

fn put_row(out: &mut Vec<u8>, values: &[Value]) {
    let r = row::encode(values);
    varint::put(out, r.len() as u64);
    out.extend_from_slice(&r);
}

fn get_row(buf: &[u8], pos: &mut usize) -> Result<Vec<Value>, FormatError> {
    let len = varint::get(buf, pos)?;
    let at = *pos;
    let len = usize::try_from(len).unwrap_or(usize::MAX);
    let r = take(buf, pos, len, "row")?;
    row::decode(r).map_err(|e| shift(e, at))
}

fn shift(e: FormatError, by: usize) -> FormatError {
    use FormatError::*;
    match e {
        Truncated { what, offset } => Truncated {
            what,
            offset: offset + by,
        },
        BadTag { tag, offset } => BadTag {
            tag,
            offset: offset + by,
        },
        NotCanonical { what, offset } => NotCanonical {
            what,
            offset: offset + by,
        },
        BadUtf8 { offset } => BadUtf8 {
            offset: offset + by,
        },
        BadVarint { offset } => BadVarint {
            offset: offset + by,
        },
        Trailing { offset } => Trailing {
            offset: offset + by,
        },
        other => other,
    }
}

/// What makes two values the same entry of a dictionary or a run: the
/// value exactly, so -0.0 and 0.0 stay apart (spec 3.1) and every NaN,
/// made canonical, is one.
#[derive(PartialEq, Eq, Hash)]
enum Exact<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(u64),
    Text(&'a str),
    Bytes(&'a [u8]),
    Timestamp(i64),
    Json(&'a [u8]),
}

fn same_key(v: &Value) -> Exact<'_> {
    match v {
        Value::Null => Exact::Null,
        Value::Bool(b) => Exact::Bool(*b),
        Value::Int(i) => Exact::Int(*i),
        Value::Float(f) if f.is_nan() => {
            Exact::Float(crate::value::CANONICAL_NAN)
        }
        Value::Float(f) => Exact::Float(f.to_bits()),
        Value::Text(t) => Exact::Text(t),
        Value::Bytes(b) => Exact::Bytes(b),
        Value::Timestamp(t) => Exact::Timestamp(*t),
        Value::Json(j) => Exact::Json(j),
    }
}

/// The values as numbers, if every one is an int, or every one a
/// timestamp: the two encodings for numbers apply. The tag says which.
fn numbers(vs: &[&Value]) -> Option<(u8, Vec<i64>)> {
    let tag = match vs.first()? {
        Value::Int(_) => T_INT,
        Value::Timestamp(_) => T_TIMESTAMP,
        _ => return None,
    };
    vs.iter()
        .map(|v| match (v, tag) {
            (Value::Int(i), T_INT) | (Value::Timestamp(i), T_TIMESTAMP) => {
                Some(*i)
            }
            _ => None,
        })
        .collect::<Option<Vec<i64>>>()
        .map(|n| (tag, n))
}

fn body_plain(vs: &[&Value]) -> Vec<u8> {
    let owned: Vec<Value> = vs.iter().map(|v| (*v).clone()).collect();
    let mut b = Vec::new();
    put_row(&mut b, &owned);
    b
}

fn body_dictionary(vs: &[&Value]) -> Vec<u8> {
    let mut dict: Vec<Value> = Vec::new();
    let mut place: HashMap<Exact, u64> = HashMap::new();
    let mut codes = Vec::with_capacity(vs.len());
    for v in vs {
        let n = *place.entry(same_key(v)).or_insert_with(|| {
            dict.push((*v).clone());
            dict.len() as u64 - 1
        });
        codes.push(n);
    }
    let mut b = Vec::new();
    put_row(&mut b, &dict);
    let w = width(dict.len().saturating_sub(1) as u64);
    b.push(w);
    pack(&mut b, &codes, w);
    b
}

fn body_runs(vs: &[&Value]) -> Vec<u8> {
    let mut runs: Vec<Value> = Vec::new();
    let mut lens: Vec<u64> = Vec::new();
    let mut last: Option<Exact> = None;
    for v in vs {
        let k = same_key(v);
        if last.as_ref() == Some(&k) {
            *lens.last_mut().expect("a run") += 1;
        } else {
            runs.push((*v).clone());
            lens.push(1);
            last = Some(k);
        }
    }
    let mut b = Vec::new();
    put_row(&mut b, &runs);
    for l in lens {
        varint::put(&mut b, l);
    }
    b
}

fn body_frame(tag: u8, ns: &[i64]) -> Vec<u8> {
    let lo = *ns.iter().min().expect("values");
    let hi = *ns.iter().max().expect("values");
    // hi - lo always fits in 64 bits unsigned.
    let w = width((hi as i128 - lo as i128) as u64);
    let offs: Vec<u64> = ns
        .iter()
        .map(|&v| (v as i128 - lo as i128) as u64)
        .collect();
    let mut b = vec![tag];
    varint::put(&mut b, varint::zigzag(lo));
    b.push(w);
    pack(&mut b, &offs, w);
    b
}

fn body_delta(tag: u8, ns: &[i64]) -> Option<Vec<u8>> {
    if ns.len() < 2 {
        return None;
    }
    let mut ds = Vec::with_capacity(ns.len() - 1);
    for p in ns.windows(2) {
        ds.push(i64::try_from(p[1] as i128 - p[0] as i128).ok()?);
    }
    let lo = *ds.iter().min().expect("deltas");
    let hi = *ds.iter().max().expect("deltas");
    let w = width((hi as i128 - lo as i128) as u64);
    let offs: Vec<u64> = ds
        .iter()
        .map(|&d| (d as i128 - lo as i128) as u64)
        .collect();
    let mut b = vec![tag];
    varint::put(&mut b, varint::zigzag(ns[0]));
    varint::put(&mut b, varint::zigzag(lo));
    b.push(w);
    pack(&mut b, &offs, w);
    Some(b)
}

/// Every encoding that applies to the values, with its body; plain
/// always does.
pub fn candidates(values: &[Value]) -> Vec<(u8, Vec<u8>)> {
    let vs: Vec<&Value> = values
        .iter()
        .filter(|v| !matches!(v, Value::Null))
        .collect();
    let mut out = vec![
        (PLAIN, body_plain(&vs)),
        (DICTIONARY, body_dictionary(&vs)),
        (RUN_LENGTH, body_runs(&vs)),
    ];
    if let Some((tag, ns)) = numbers(&vs) {
        out.push((FRAME, body_frame(tag, &ns)));
        if let Some(b) = body_delta(tag, &ns) {
            out.push((DELTA, b));
        }
    }
    out
}

/// A chunk with a given encoding (one `candidates` offered).
pub fn encode_with(values: &[Value], enc: u8, body: &[u8]) -> Vec<u8> {
    let nulls = values.iter().filter(|v| matches!(v, Value::Null)).count();
    let mut out = vec![enc];
    varint::put(&mut out, values.len() as u64);
    varint::put(&mut out, nulls as u64);
    if nulls > 0 {
        let start = out.len();
        out.resize(start + values.len().div_ceil(8), 0);
        for (i, v) in values.iter().enumerate() {
            if !matches!(v, Value::Null) {
                out[start + i / 8] |= 1 << (i % 8);
            }
        }
    }
    out.extend_from_slice(body);
    out
}

/// The smallest chunk for these values (spec 3.4): on equal sizes, the
/// lower encoding number, so every build writes the same bytes.
pub fn encode(values: &[Value]) -> Vec<u8> {
    let mut best: Option<(u8, Vec<u8>)> = None;
    for (enc, body) in candidates(values) {
        if best.as_ref().is_none_or(|b| body.len() < b.1.len()) {
            best = Some((enc, body));
        }
    }
    let (enc, body) = best.expect("plain always applies");
    encode_with(values, enc, &body)
}

/// A chunk back into its rows' values (spec 3.4).
pub fn decode(buf: &[u8]) -> Result<Chunk, FormatError> {
    let mut pos = 0;
    let enc = *take(buf, &mut pos, 1, "chunk encoding")?
        .first()
        .expect("1");
    let rows = varint::get(buf, &mut pos)?;
    if rows > MAX_ROWS as u64 {
        return Err(FormatError::TooLarge {
            what: "chunk rows",
            len: rows,
            max: MAX_ROWS as u64,
        });
    }
    let rows = rows as usize;
    let at = pos;
    let nulls = varint::get(buf, &mut pos)? as usize;
    if nulls > rows {
        return Err(bad("more NULLs than rows", at));
    }
    let valid: Option<Vec<bool>> = if nulls > 0 {
        let at = pos;
        let b = take(buf, &mut pos, rows.div_ceil(8), "validity bitmap")?;
        let v: Vec<bool> =
            (0..rows).map(|i| b[i / 8] >> (i % 8) & 1 == 1).collect();
        let set = v.iter().filter(|x| **x).count();
        let tail = !rows.is_multiple_of(8) && b[rows / 8] >> (rows % 8) != 0;
        if set != rows - nulls || tail {
            return Err(bad(
                "validity bitmap does not match the NULL count",
                at,
            ));
        }
        Some(v)
    } else {
        None
    };
    let n = rows - nulls;
    let body_at = pos;
    let data = match enc {
        PLAIN => {
            let vs = get_row(buf, &mut pos)?;
            if vs.len() != n || vs.iter().any(|v| matches!(v, Value::Null)) {
                return Err(bad("plain chunk has the wrong values", body_at));
            }
            Data::Values(vs)
        }
        DICTIONARY => {
            let dict = get_row(buf, &mut pos)?;
            let at = pos;
            let w = *take(buf, &mut pos, 1, "code width")?.first().expect("1");
            let codes = unpack(buf, &mut pos, n, w)?;
            if codes.iter().any(|&c| c >= dict.len() as u64) {
                return Err(bad("code outside the dictionary", at));
            }
            if dict.iter().any(|v| matches!(v, Value::Null)) {
                return Err(bad("NULL in a dictionary", body_at));
            }
            Data::Coded {
                dict,
                codes: codes.into_iter().map(|c| c as u32).collect(),
            }
        }
        RUN_LENGTH => {
            let runs = get_row(buf, &mut pos)?;
            let mut codes = Vec::with_capacity(n);
            for i in 0..runs.len() {
                let at = pos;
                let l = varint::get(buf, &mut pos)? as usize;
                // Chapter 24: `codes.len() + l` wrapped around for a huge
                // l (the fuzzer's 0xff... varint), passed, and
                // `repeat_n` then asked for more memory than exists.
                if l == 0 || l > n - codes.len() {
                    return Err(bad("run lengths do not add up", at));
                }
                codes.extend(std::iter::repeat_n(i as u32, l));
            }
            if codes.len() != n || runs.iter().any(|v| matches!(v, Value::Null))
            {
                return Err(bad("run lengths do not add up", body_at));
            }
            Data::Coded { dict: runs, codes }
        }
        FRAME | DELTA => {
            let tag =
                *take(buf, &mut pos, 1, "number tag")?.first().expect("1");
            let make: fn(i64) -> Value = match tag {
                T_INT => Value::Int,
                T_TIMESTAMP => Value::Timestamp,
                t => {
                    return Err(FormatError::BadTag {
                        tag: t,
                        offset: body_at,
                    });
                }
            };
            let first = if enc == DELTA {
                Some(varint::unzigzag(varint::get(buf, &mut pos)?))
            } else {
                None
            };
            let base = varint::unzigzag(varint::get(buf, &mut pos)?);
            let at = pos;
            let w = *take(buf, &mut pos, 1, "bit width")?.first().expect("1");
            let count = match first {
                Some(_) if n == 0 => return Err(bad("empty delta chunk", at)),
                Some(_) => n - 1,
                None => n,
            };
            let nums = unpack(buf, &mut pos, count, w)?;
            let over = || bad("number out of range", at);
            let mut vs = Vec::with_capacity(n);
            match first {
                None => {
                    for u in nums {
                        let v = i64::try_from(base as i128 + u as i128)
                            .map_err(|_| over())?;
                        vs.push(make(v));
                    }
                }
                Some(f) => {
                    let mut v = f;
                    vs.push(make(v));
                    for u in nums {
                        v = i64::try_from(v as i128 + base as i128 + u as i128)
                            .map_err(|_| over())?;
                        vs.push(make(v));
                    }
                }
            }
            Data::Values(vs)
        }
        _ => return Err(bad("unknown chunk encoding", 0)),
    };
    if pos != buf.len() {
        return Err(FormatError::Trailing { offset: pos });
    }
    // The NULL rows back in their places.
    let data = match (valid, data) {
        (None, d) => d,
        (Some(valid), Data::Values(vs)) => {
            let mut it = vs.into_iter();
            Data::Values(
                valid
                    .iter()
                    .map(|&ok| {
                        if ok {
                            it.next().expect("counted")
                        } else {
                            Value::Null
                        }
                    })
                    .collect(),
            )
        }
        (Some(valid), Data::Coded { mut dict, codes }) => {
            let null = dict.len() as u32;
            dict.push(Value::Null);
            let mut it = codes.into_iter();
            let codes = valid
                .iter()
                .map(|&ok| {
                    if ok {
                        it.next().expect("counted")
                    } else {
                        null
                    }
                })
                .collect();
            Data::Coded { dict, codes }
        }
    };
    Ok(Chunk {
        encoding: enc,
        data,
    })
}

/// The smallest and largest value that is not NULL, by key order (spec
/// 3.2.1): a **zone map** entry. Comparisons use the same order (spec
/// 11.3), so a filter that no value between the two can pass skips the
/// chunk unread. None when every value is NULL.
pub fn zone(values: &[Value]) -> Option<(Value, Value)> {
    let mut vs = values.iter().filter(|v| !matches!(v, Value::Null));
    let first = vs.next()?;
    let (mut lo, mut hi) = (first, first);
    for v in vs {
        if v.key_cmp(lo).is_lt() {
            lo = v;
        }
        if v.key_cmp(hi).is_gt() {
            hi = v;
        }
    }
    Some((lo.clone(), hi.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(vs: Vec<Value>) -> u8 {
        let b = encode(&vs);
        let c = decode(&b).expect("decodes");
        assert_eq!(c.data.values(), vs);
        // Each candidate decodes to the same values too.
        for (enc, body) in candidates(&vs) {
            let d = decode(&encode_with(&vs, enc, &body)).expect("decodes");
            assert_eq!(d.data.values(), vs, "{}", NAMES[enc as usize]);
        }
        c.encoding
    }

    #[test]
    fn each_encoding_wins_somewhere() {
        let ids: Vec<Value> = (1000..2024).map(Value::Int).collect();
        assert_eq!(round(ids), DELTA);
        let few: Vec<Value> = (0..1024)
            .map(|i| Value::Text(["Pune", "Cork", "Osaka"][i * 7 % 3].into()))
            .collect();
        assert_eq!(round(few), DICTIONARY);
        let runs: Vec<Value> = (0..1024).map(|i| Value::Int(i / 300)).collect();
        assert_eq!(round(runs), RUN_LENGTH);
        let spread: Vec<Value> = (0..1024)
            .map(|i| Value::Int(4000 + (i * 7919) % 400))
            .collect();
        assert_eq!(round(spread), FRAME);
        let words: Vec<Value> = (0..50)
            .map(|i| Value::Text(format!("w{i}x{}", i * i)))
            .collect();
        assert_eq!(round(words), PLAIN);
    }

    #[test]
    fn nulls_mixed_types_and_edges() {
        round(vec![]);
        round(vec![Value::Null, Value::Null]);
        round(vec![
            Value::Int(i64::MIN),
            Value::Null,
            Value::Int(i64::MAX),
        ]);
        round(vec![
            Value::Int(i64::MAX),
            Value::Int(i64::MIN),
            Value::Int(0),
        ]);
        round(vec![
            Value::Float(-0.0),
            Value::Float(0.0),
            Value::Float(f64::NAN),
        ]);
        round(vec![Value::Int(1), Value::Text("a".into()), Value::Null]);
        round(vec![Value::Timestamp(5); 9]);
        let a = Value::Float(-0.0);
        let b = decode(&encode(&[a.clone(), Value::Float(0.0)])).expect("ok");
        let Value::Float(x) = b.data.get(0) else {
            panic!()
        };
        assert!(x.is_sign_negative());
    }

    #[test]
    fn zone_maps() {
        let vs =
            vec![Value::Int(5), Value::Null, Value::Int(-2), Value::Int(9)];
        assert_eq!(zone(&vs), Some((Value::Int(-2), Value::Int(9))));
        assert_eq!(zone(&[Value::Null]), None);
        let mixed = zone(&[Value::Text("a".into()), Value::Int(7)]);
        assert_eq!(mixed, Some((Value::Int(7), Value::Text("a".into()))));
    }

    #[test]
    fn damaged_chunks_are_errors_never_panics() {
        let vs: Vec<Value> = (0..300)
            .map(|i| match i % 5 {
                0 => Value::Null,
                _ => Value::Int(i * 3),
            })
            .collect();
        let mut s = 7u64;
        for (enc, body) in candidates(&vs) {
            let good = encode_with(&vs, enc, &body);
            for cut in 0..good.len() {
                let _ = decode(&good[..cut]);
            }
            for _ in 0..2000 {
                let mut b = good.clone();
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let i = (s >> 33) as usize % b.len();
                b[i] ^= 1 << ((s >> 20) % 8);
                let _ = decode(&b);
            }
        }
    }
}
