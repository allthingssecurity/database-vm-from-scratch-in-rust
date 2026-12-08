//! The order-preserving key encoding (spec 3.2): a tuple of values
//! becomes bytes, and comparing two keys byte by byte (memcmp) gives the
//! same answer as comparing the tuples value by value. Every component
//! starts with a type tag; numbers are big-endian so that the most
//! significant byte is compared first.

use crate::FormatError;
use crate::value::{CANONICAL_NAN, Value, canonical_float};
use std::cmp::Ordering;

pub const TAG_NULL: u8 = 0x01;
pub const TAG_FALSE: u8 = 0x02;
pub const TAG_TRUE: u8 = 0x03;
/// Integers use 0x0C to 0x1C: 0x14 is zero, 0x14 + n a positive number
/// of n bytes, 0x14 - n a negative one (FoundationDB's tuple layer).
pub const TAG_INT_ZERO: u8 = 0x14;
pub const TAG_FLOAT: u8 = 0x21;
pub const TAG_TEXT: u8 = 0x30;
pub const TAG_BYTES: u8 = 0x31;
pub const TAG_TIMESTAMP: u8 = 0x32;
/// Chapter 16: a document, its encoding escaped as bytes are (spec
/// 3.2.1, the first of the tags reserved for later types).
pub const TAG_JSON: u8 = 0x40;

/// The longest encoded key the store accepts (spec 3.5; chapter 5 needs
/// at least four keys to fit in an interior page).
pub const MAX_KEY_LEN: usize = 512;

/// The direction of one key component. A descending component is the
/// ascending encoding with every byte inverted (spec 3.2.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Asc,
    Desc,
}

/// Appends one component.
pub fn encode_value(out: &mut Vec<u8>, v: &Value, dir: Dir) {
    let start = out.len();
    match v {
        Value::Null => out.push(TAG_NULL),
        Value::Bool(false) => out.push(TAG_FALSE),
        Value::Bool(true) => out.push(TAG_TRUE),
        Value::Int(i) => encode_int(out, *i),
        Value::Float(f) => {
            out.push(TAG_FLOAT);
            out.extend_from_slice(&float_key_bits(*f).to_be_bytes());
        }
        Value::Text(s) => encode_escaped(out, TAG_TEXT, s.as_bytes()),
        Value::Bytes(b) => encode_escaped(out, TAG_BYTES, b),
        Value::Json(b) => encode_escaped(out, TAG_JSON, b),
        Value::Timestamp(t) => {
            // A fixed eight bytes: flipping the sign bit makes the
            // two's complement order the unsigned order.
            out.push(TAG_TIMESTAMP);
            out.extend_from_slice(&((*t as u64) ^ (1 << 63)).to_be_bytes());
        }
    }
    if dir == Dir::Desc {
        for b in &mut out[start..] {
            *b = !*b;
        }
    }
}

/// A tuple of ascending components.
pub fn encode(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        encode_value(&mut out, v, Dir::Asc);
    }
    out
}

/// A tuple with a direction per component.
pub fn encode_dir(parts: &[(Value, Dir)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (v, d) in parts {
        encode_value(&mut out, v, *d);
    }
    out
}

fn encode_int(out: &mut Vec<u8>, i: i64) {
    if i == 0 {
        out.push(TAG_INT_ZERO);
        return;
    }
    let mag = i.unsigned_abs();
    let n = 8 - (mag.leading_zeros() / 8) as usize; // bytes needed
    let be = mag.to_be_bytes();
    if i > 0 {
        out.push(TAG_INT_ZERO + n as u8);
        out.extend_from_slice(&be[8 - n..]);
    } else {
        // One's complement: a bigger magnitude gives smaller bytes, and
        // more bytes give a smaller tag, so -300 sorts before -2.
        out.push(TAG_INT_ZERO - n as u8);
        out.extend(be[8 - n..].iter().map(|b| !b));
    }
}

/// IEEE 754 bits turned into an unsigned number with the same order:
/// for a negative float flip every bit, otherwise flip only the sign.
/// -0.0 and all NaNs are made canonical first (spec 3.2.3).
fn float_key_bits(f: f64) -> u64 {
    let bits = canonical_float(f).to_bits();
    if bits >> 63 == 1 {
        !bits
    } else {
        bits ^ (1 << 63)
    }
}

/// Text and bytes: 0x00 becomes 0x00 0xFF and the end is 0x00 0x01, so
/// no encoded string is a prefix of another (spec 3.2.4).
fn encode_escaped(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    out.push(tag);
    for &b in bytes {
        out.push(b);
        if b == 0 {
            out.push(0xff);
        }
    }
    out.extend_from_slice(&[0x00, 0x01]);
}

/// Decodes a whole key back into its components. A descending component
/// is recognised by its inverted tag (0xB0 and above).
pub fn decode(key: &[u8]) -> Result<Vec<(Value, Dir)>, FormatError> {
    let mut parts = Vec::new();
    let mut pos = 0;
    while pos < key.len() {
        parts.push(decode_one(key, &mut pos)?);
    }
    Ok(parts)
}

/// Reads bytes of one component, undoing the inversion of a
/// descending one.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    mask: u8,
}

impl Reader<'_> {
    fn byte(&mut self, what: &'static str) -> Result<u8, FormatError> {
        let b = self.buf.get(self.pos).ok_or(FormatError::Truncated {
            what,
            offset: self.pos,
        })?;
        self.pos += 1;
        Ok(b ^ self.mask)
    }

    fn u64_be(&mut self, n: usize) -> Result<u64, FormatError> {
        let mut v = 0u64;
        for _ in 0..n {
            v = (v << 8) | self.byte("number")? as u64;
        }
        Ok(v)
    }
}

fn decode_one(
    buf: &[u8],
    pos: &mut usize,
) -> Result<(Value, Dir), FormatError> {
    let start = *pos;
    let (mask, dir) = if buf[start] >= 0x80 {
        (0xff, Dir::Desc)
    } else {
        (0x00, Dir::Asc)
    };
    let mut r = Reader {
        buf,
        pos: start,
        mask,
    };
    let tag = r.byte("key")?;
    let v = match tag {
        TAG_NULL => Value::Null,
        TAG_FALSE => Value::Bool(false),
        TAG_TRUE => Value::Bool(true),
        0x0c..=0x1c => decode_int(&mut r, tag, start)?,
        TAG_FLOAT => {
            let t = r.u64_be(8)?;
            let bits = if t >> 63 == 1 { t ^ (1 << 63) } else { !t };
            let f = f64::from_bits(bits);
            let nan_ok = !f.is_nan() || bits == CANONICAL_NAN;
            if !nan_ok || bits == 1 << 63 {
                return Err(FormatError::NotCanonical {
                    what: "float",
                    offset: start,
                });
            }
            Value::Float(f)
        }
        TAG_TEXT => {
            let b = decode_escaped(&mut r)?;
            let s = String::from_utf8(b).map_err(|e| FormatError::BadUtf8 {
                offset: start + 1 + e.utf8_error().valid_up_to(),
            })?;
            Value::Text(s)
        }
        TAG_BYTES => Value::Bytes(decode_escaped(&mut r)?),
        TAG_JSON => {
            let b = decode_escaped(&mut r)?;
            crate::json::validate(&b).map_err(|_| FormatError::BadJson {
                what: "document in a key",
                offset: start + 1,
            })?;
            Value::Json(b)
        }
        TAG_TIMESTAMP => Value::Timestamp((r.u64_be(8)? ^ (1 << 63)) as i64),
        _ => {
            return Err(FormatError::BadTag {
                tag: buf[start],
                offset: start,
            });
        }
    };
    *pos = r.pos;
    Ok((v, dir))
}

fn decode_int(
    r: &mut Reader,
    tag: u8,
    start: usize,
) -> Result<Value, FormatError> {
    if tag == TAG_INT_ZERO {
        return Ok(Value::Int(0));
    }
    let negative = tag < TAG_INT_ZERO;
    let n = tag.abs_diff(TAG_INT_ZERO) as usize;
    let raw = r.u64_be(n)?;
    let mag = if negative {
        !raw & (u64::MAX >> (64 - 8 * n))
    } else {
        raw
    };
    // A leading zero byte, or a magnitude out of range, would give one
    // value two encodings; a database must never accept that.
    let too_big = if negative {
        mag > 1 << 63
    } else {
        mag > i64::MAX as u64
    };
    if mag >> (8 * (n - 1)) == 0 || too_big {
        return Err(FormatError::NotCanonical {
            what: "integer",
            offset: start,
        });
    }
    Ok(Value::Int(if negative {
        (mag as i64).wrapping_neg()
    } else {
        mag as i64
    }))
}

fn decode_escaped(r: &mut Reader) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    loop {
        let b = r.byte("string")?;
        if b != 0 {
            out.push(b);
            continue;
        }
        match r.byte("string")? {
            0xff => out.push(0),
            0x01 => return Ok(out),
            _ => return Err(FormatError::BadEscape { offset: r.pos - 1 }),
        }
    }
}

/// The order of tuples by value: component by component, a descending
/// component reversed, and a tuple before every longer tuple it is a
/// prefix of. Tests check that memcmp on encoded keys agrees.
pub fn tuple_cmp(a: &[(Value, Dir)], b: &[(Value, Dir)]) -> Ordering {
    for ((va, da), (vb, _)) in a.iter().zip(b) {
        let o = va.key_cmp(vb);
        let o = if *da == Dir::Desc { o.reverse() } else { o };
        if o != Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

/// Lowercase hex, two digits per byte, for printing keys.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
