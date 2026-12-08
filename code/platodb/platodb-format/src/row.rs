//! The row encoding (spec 3.1): how a list of values is stored as the
//! value part of a key-value pair. Rows are never compared byte by byte,
//! so they use what is compact and quick to decode: a header with one
//! type byte per column, then the bodies, numbers little-endian.
//!
//! ```text
//! row    = count:varint  type:u8 * count  body * count
//! body   = (null, false, true: nothing)
//!          int, timestamp: zigzag varint
//!          float: 8 bytes, little-endian IEEE 754
//!          text, bytes: length:varint, then the bytes
//!          json (chapter 16): length:varint, then the document's
//!          encoding (spec 3.3), checked when read
//! ```

use crate::value::{CANONICAL_NAN, Value};
use crate::{FormatError, varint};

pub const T_NULL: u8 = 0;
pub const T_FALSE: u8 = 1;
pub const T_TRUE: u8 = 2;
pub const T_INT: u8 = 3;
pub const T_FLOAT: u8 = 4;
pub const T_TEXT: u8 = 5;
pub const T_BYTES: u8 = 6;
pub const T_TIMESTAMP: u8 = 7;
pub const T_JSON: u8 = 8;

/// Spec 3.5: at most 4,096 columns in a row.
pub const MAX_COLUMNS: u64 = 4096;

pub fn encode(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    varint::put(&mut out, values.len() as u64);
    for v in values {
        out.push(match v {
            Value::Null => T_NULL,
            Value::Bool(false) => T_FALSE,
            Value::Bool(true) => T_TRUE,
            Value::Int(_) => T_INT,
            Value::Float(_) => T_FLOAT,
            Value::Text(_) => T_TEXT,
            Value::Bytes(_) => T_BYTES,
            Value::Timestamp(_) => T_TIMESTAMP,
            Value::Json(_) => T_JSON,
        });
    }
    for v in values {
        match v {
            Value::Int(i) | Value::Timestamp(i) => {
                varint::put(&mut out, varint::zigzag(*i))
            }
            Value::Float(f) => {
                // Unlike a key, a row keeps -0.0: the key is allowed to
                // lose it because the row still has it. NaN is made
                // canonical everywhere (spec 2.1.4).
                let bits = if f.is_nan() {
                    CANONICAL_NAN
                } else {
                    f.to_bits()
                };
                out.extend_from_slice(&bits.to_le_bytes());
            }
            Value::Text(s) => put_bytes(&mut out, s.as_bytes()),
            Value::Bytes(b) | Value::Json(b) => put_bytes(&mut out, b),
            Value::Null | Value::Bool(_) => {}
        }
    }
    out
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    varint::put(out, b.len() as u64);
    out.extend_from_slice(b);
}

pub fn decode(buf: &[u8]) -> Result<Vec<Value>, FormatError> {
    let mut pos = 0;
    let n = varint::get(buf, &mut pos)?;
    if n > MAX_COLUMNS {
        return Err(FormatError::TooLarge {
            what: "column count",
            len: n,
            max: MAX_COLUMNS,
        });
    }
    let header_at = pos;
    let types = take(buf, &mut pos, n as usize, "row header")?;
    let mut values = Vec::with_capacity(types.len());
    for (i, &t) in types.iter().enumerate() {
        let at = pos;
        values.push(match t {
            T_NULL => Value::Null,
            T_FALSE => Value::Bool(false),
            T_TRUE => Value::Bool(true),
            T_INT => Value::Int(varint::unzigzag(varint::get(buf, &mut pos)?)),
            T_TIMESTAMP => {
                Value::Timestamp(varint::unzigzag(varint::get(buf, &mut pos)?))
            }
            T_FLOAT => {
                let b = take(buf, &mut pos, 8, "float")?;
                let bits = u64::from_le_bytes(b.try_into().expect("8 bytes"));
                let f = f64::from_bits(bits);
                if f.is_nan() && bits != CANONICAL_NAN {
                    return Err(FormatError::NotCanonical {
                        what: "NaN",
                        offset: at,
                    });
                }
                Value::Float(f)
            }
            // A document read from a file is checked before any
            // reader trusts its offsets (spec 3.3).
            T_JSON => {
                let len = varint::get(buf, &mut pos)?;
                let body_at = pos;
                let len = usize::try_from(len).unwrap_or(usize::MAX);
                let b = take(buf, &mut pos, len, "json")?;
                crate::json::validate(b).map_err(|e| shift(e, body_at))?;
                Value::Json(b.to_vec())
            }
            T_TEXT | T_BYTES => {
                let len = varint::get(buf, &mut pos)?;
                let body_at = pos;
                let len = usize::try_from(len).unwrap_or(usize::MAX);
                let b = take(buf, &mut pos, len, "string")?.to_vec();
                if t == T_BYTES {
                    Value::Bytes(b)
                } else {
                    Value::Text(String::from_utf8(b).map_err(|e| {
                        FormatError::BadUtf8 {
                            offset: body_at + e.utf8_error().valid_up_to(),
                        }
                    })?)
                }
            }
            _ => {
                return Err(FormatError::BadTag {
                    tag: t,
                    offset: header_at + i,
                });
            }
        });
    }
    if pos != buf.len() {
        return Err(FormatError::Trailing { offset: pos });
    }
    Ok(values)
}

/// An error inside a nested value, with its offset made relative to the
/// whole row.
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
        BadJson { what, offset } => BadJson {
            what,
            offset: offset + by,
        },
        e => e,
    }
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
