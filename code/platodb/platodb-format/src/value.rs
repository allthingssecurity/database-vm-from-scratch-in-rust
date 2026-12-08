//! The values a platodb program computes with and stores (spec 2.1), and
//! the one order every key follows (spec 3.2.1).

use std::cmp::Ordering;
use std::fmt;

/// One value. Text is UTF-8 by construction (a Rust `String`); bytes are
/// anything. A timestamp is microseconds since 1970-01-01T00:00:00Z.
/// Chapter 16: a document, as its binary encoding (spec 3.3), which only
/// `json::parse`, `json::encode` and a validating decoder make.
#[derive(Debug, Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Timestamp(i64),
    Json(Vec<u8>),
}

/// The bits every NaN becomes: positive, quiet, no payload.
pub const CANONICAL_NAN: u64 = 0x7ff8_0000_0000_0000;

/// The one NaN and the one zero that platodb stores (spec 2.1.4). Native
/// and WebAssembly arithmetic may produce NaNs with different signs and
/// payloads; this makes them the same bytes everywhere.
pub fn canonical_float(f: f64) -> f64 {
    if f.is_nan() {
        f64::from_bits(CANONICAL_NAN)
    } else if f == 0.0 {
        0.0 // also turns -0.0 into +0.0
    } else {
        f
    }
}

/// ASCII-only case folding for the NOCASE collation (spec 3.2.4): 'A' to
/// 'Z' become 'a' to 'z', every other character stays. Folding down, as
/// SQLite does, puts '_' (0x5F) before letters under NOCASE.
pub fn fold_nocase(s: &str) -> String {
    s.to_ascii_lowercase()
}

impl Value {
    /// The type's place in the key order: NULL first, then bool, int,
    /// float, text, bytes, timestamp, json, as their key tags are
    /// ordered.
    pub fn rank(&self) -> u8 {
        match self {
            Value::Null => 0,
            Value::Bool(_) => 1,
            Value::Int(_) => 2,
            Value::Float(_) => 3,
            Value::Text(_) => 4,
            Value::Bytes(_) => 5,
            Value::Timestamp(_) => 6,
            Value::Json(_) => 7,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Text(_) => "text",
            Value::Bytes(_) => "bytes",
            Value::Timestamp(_) => "timestamp",
            Value::Json(_) => "json",
        }
    }

    /// The order keys follow, computed from the values rather than from
    /// their bytes (spec 3.2.1). The key encoding is correct when
    /// comparing encoded keys with memcmp gives the same answer.
    pub fn key_cmp(&self, other: &Value) -> Ordering {
        use Value::*;
        match (self, other) {
            (Null, Null) => Ordering::Equal,
            (Bool(a), Bool(b)) => a.cmp(b),
            (Int(a), Int(b)) => a.cmp(b),
            (Float(a), Float(b)) => {
                canonical_float(*a).total_cmp(&canonical_float(*b))
            }
            (Text(a), Text(b)) => a.as_bytes().cmp(b.as_bytes()),
            (Bytes(a), Bytes(b)) => a.cmp(b),
            (Timestamp(a), Timestamp(b)) => a.cmp(b),
            // Documents order by their encodings: an order every build
            // agrees on, equal exactly when the documents are (spec
            // 3.3), though not one a person would choose.
            (Json(a), Json(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// Equality as the key sees it: -0.0 equals 0.0 and NaN equals NaN.
impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        self.key_cmp(other) == Ordering::Equal
    }
}

impl Eq for Value {}

impl PartialOrd for Value {
    fn partial_cmp(&self, other: &Value) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Value {
    fn cmp(&self, other: &Value) -> Ordering {
        self.key_cmp(other)
    }
}

/// Values print as platodb literals: NULL, true, 42, 2.5, nan, inf,
/// 'it''s', x'00ff', ts:1700000000000000, json'{"a": 1}'. Control
/// characters and the backslash in text print as \xNN escapes, so
/// output stays one line.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "NULL"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) if x.is_nan() => write!(f, "nan"),
            Value::Float(x) if x.is_infinite() => {
                write!(f, "{}", if *x > 0.0 { "inf" } else { "-inf" })
            }
            Value::Float(x) => write!(f, "{x:?}"),
            Value::Text(s) => quoted(f, s),
            // A document as its JSON text; bytes that are not a valid
            // encoding (a bug, never stored) print as hex.
            Value::Json(b) => match crate::json::to_text(b) {
                Ok(t) => {
                    write!(f, "json")?;
                    quoted(f, &t)
                }
                Err(_) => write!(f, "json:x'{}'", crate::key::hex(b)),
            },
            Value::Bytes(b) => {
                write!(f, "x'")?;
                for byte in b {
                    write!(f, "{byte:02x}")?;
                }
                write!(f, "'")
            }
            Value::Timestamp(t) => write!(f, "ts:{t}"),
        }
    }
}

/// Text as a literal: in quotes, `'` doubled, control characters and
/// the backslash as \xNN and \\.
fn quoted(f: &mut fmt::Formatter<'_>, s: &str) -> fmt::Result {
    write!(f, "'")?;
    for c in s.chars() {
        match c {
            '\'' => write!(f, "''")?,
            '\\' => write!(f, "\\\\")?,
            c if (c as u32) < 0x20 || c == '\x7f' => {
                write!(f, "\\x{:02x}", c as u32)?
            }
            c => write!(f, "{c}")?,
        }
    }
    write!(f, "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeros_and_nans_are_one_value() {
        assert_eq!(Value::Float(-0.0), Value::Float(0.0));
        let odd_nan = f64::from_bits(0xfff8_0000_0000_0001);
        assert_eq!(Value::Float(odd_nan), Value::Float(f64::NAN));
        assert_eq!(canonical_float(odd_nan).to_bits(), CANONICAL_NAN);
        assert!(Value::Float(f64::INFINITY) < Value::Float(f64::NAN));
    }

    #[test]
    fn type_order() {
        let v = [
            Value::Null,
            Value::Bool(true),
            Value::Int(i64::MAX),
            Value::Float(f64::NEG_INFINITY),
            Value::Text(String::new()),
            Value::Bytes(vec![]),
            Value::Timestamp(i64::MIN),
        ];
        for w in v.windows(2) {
            assert_eq!(w[0].key_cmp(&w[1]), Ordering::Less);
        }
    }

    #[test]
    fn nocase_folds_ascii_only_and_down() {
        assert_eq!(fold_nocase("Pune_ÉÄ"), "pune_ÉÄ");
        assert!(fold_nocase("A").as_bytes() > "_".as_bytes());
    }

    #[test]
    fn literals() {
        let t = Value::Text("it's\0\\".to_string());
        assert_eq!(t.to_string(), r"'it''s\x00\\'");
        assert_eq!(Value::Float(2.0).to_string(), "2.0");
        assert_eq!(Value::Float(-0.0).to_string(), "-0.0");
        assert_eq!(Value::Bytes(vec![0, 255]).to_string(), "x'00ff'");
    }
}
