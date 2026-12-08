//! platodb's seven types as PostgreSQL types: the type OID each one goes
//! out as, and the text and binary forms of values both ways. Text is
//! PostgreSQL's output format for the type; binary is its `send`/`recv`
//! format (big-endian integers, IEEE floats, microseconds since
//! 2000-01-01 for a timestamp).

use platodb::{Type, Value, script};

/// PostgreSQL's type OIDs (`pg_type.oid`, fixed for built-in types).
pub mod oid {
    pub const UNKNOWN_0: u32 = 0;
    pub const BOOL: u32 = 16;
    pub const BYTEA: u32 = 17;
    pub const INT8: u32 = 20;
    pub const INT2: u32 = 21;
    pub const INT4: u32 = 23;
    pub const TEXT: u32 = 25;
    pub const JSON: u32 = 114;
    pub const FLOAT4: u32 = 700;
    pub const FLOAT8: u32 = 701;
    pub const UNKNOWN: u32 = 705;
    pub const VARCHAR: u32 = 1043;
    pub const TIMESTAMP: u32 = 1114;
    pub const TIMESTAMPTZ: u32 = 1184;
    pub const JSONB: u32 = 3802;
}

/// The PostgreSQL type a platodb type goes out as: integers are 64-bit
/// (`bigint`), floats `double precision`, documents `jsonb`.
pub fn type_oid(t: Type) -> u32 {
    match t {
        Type::Bool => oid::BOOL,
        Type::Int => oid::INT8,
        Type::Float => oid::FLOAT8,
        Type::Text => oid::TEXT,
        Type::Bytes => oid::BYTEA,
        Type::Timestamp => oid::TIMESTAMP,
        Type::Json => oid::JSONB,
    }
}

/// `pg_type.typlen`: bytes of a fixed-size type, -1 for a varying one.
pub fn type_len(t: Type) -> i16 {
    match t {
        Type::Bool => 1,
        Type::Int | Type::Float | Type::Timestamp => 8,
        _ => -1,
    }
}

/// The name `format_type` gives (psql's `\d`).
pub fn type_name(t: Type) -> &'static str {
    match t {
        Type::Bool => "boolean",
        Type::Int => "bigint",
        Type::Float => "double precision",
        Type::Text => "text",
        Type::Bytes => "bytea",
        Type::Timestamp => "timestamp without time zone",
        Type::Json => "jsonb",
    }
}

/// 2000-01-01 00:00:00 in microseconds since 1970: PostgreSQL's epoch
/// for binary timestamps.
const PG_EPOCH: i64 = 946_684_800_000_000;

/// PostgreSQL's text for a value; None for NULL.
pub fn text(v: &Value) -> Option<String> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => (if *b { "t" } else { "f" }).to_string(),
        Value::Float(x) => float_text(*x),
        Value::Timestamp(_) => {
            let mut s = script::plain(v)?;
            // PostgreSQL drops the trailing zeros of the fraction.
            if s.contains('.') {
                while s.ends_with('0') {
                    s.pop();
                }
            }
            s
        }
        other => script::plain(other)?,
    })
}

/// float8out: the shortest text that reads back as the same double, in
/// exponent form when the exponent is below -4 or at least 15
/// (PostgreSQL's `double_to_shortest_decimal`).
pub fn float_text(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let e = format!("{x:e}");
    let (mantissa, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    if (-4..15).contains(&exp) {
        format!("{x}")
    } else {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exp.abs())
    }
}

/// The binary form of a value (not NULL).
pub fn binary(v: &Value) -> Vec<u8> {
    match v {
        Value::Null => Vec::new(),
        Value::Bool(b) => vec![u8::from(*b)],
        Value::Int(i) => i.to_be_bytes().to_vec(),
        Value::Float(x) => x.to_bits().to_be_bytes().to_vec(),
        Value::Text(s) => s.as_bytes().to_vec(),
        Value::Bytes(b) => b.clone(),
        Value::Timestamp(t) => (t - PG_EPOCH).to_be_bytes().to_vec(),
        Value::Json(_) => {
            let mut b = vec![1];
            b.extend_from_slice(text(v).unwrap_or_default().as_bytes());
            b
        }
    }
}

/// An argument that does not read as its type: PostgreSQL's 22P02 (or
/// 22007/22008 for a timestamp), and the message.
pub type Bad = (&'static str, String);

fn invalid(what: &str, s: &str) -> Bad {
    (
        "22P02",
        format!("invalid input syntax for type {what}: \"{s}\""),
    )
}

/// An argument in text form, read as the parameter's type.
pub fn from_text(s: &str, t: Type) -> Result<Value, Bad> {
    let v = s.trim();
    Ok(match t {
        Type::Text => Value::Text(s.to_string()),
        Type::Int => Value::Int(v.parse().map_err(|_| invalid("bigint", s))?),
        Type::Float => Value::Float(match v.to_ascii_lowercase().as_str() {
            "infinity" | "+infinity" | "inf" => f64::INFINITY,
            "-infinity" | "-inf" => f64::NEG_INFINITY,
            "nan" => f64::NAN,
            _ => v.parse().map_err(|_| invalid("double precision", s))?,
        }),
        Type::Bool => Value::Bool(match v.to_ascii_lowercase().as_str() {
            "t" | "true" | "y" | "yes" | "on" | "1" => true,
            "f" | "false" | "n" | "no" | "off" | "0" => false,
            _ => return Err(invalid("boolean", s)),
        }),
        Type::Bytes => match v.strip_prefix("\\x") {
            Some(hex) => Value::Bytes(unhex(hex).ok_or_else(|| {
                ("22P02", "invalid hexadecimal data".to_string())
            })?),
            None => Value::Bytes(s.as_bytes().to_vec()),
        },
        Type::Timestamp => {
            let t = platodb_vm::input::timestamp(v).map_err(|code| {
                (
                    code,
                    format!("invalid input syntax for type timestamp: \"{s}\""),
                )
            })?;
            Value::Timestamp(t)
        }
        Type::Json => Value::Json(
            platodb_format::json::parse(s).map_err(|_| invalid("json", s))?,
        ),
    })
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    if !h.len().is_multiple_of(2) {
        return None;
    }
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(h.get(i..i + 2)?, 16).ok())
        .collect()
}

/// An argument in binary form. The client names its type (`oid`, from
/// Parse; 0 if it left it to the server, then the parameter's type is
/// the one to read). A value of another type than the parameter's goes
/// through its text, as an assignment cast would.
pub fn from_binary(b: &[u8], oid_: u32, t: Type) -> Result<Value, Bad> {
    let wrong = || {
        (
            "22P03",
            format!(
                "incorrect binary data format in bind parameter (type {oid_})"
            ),
        )
    };
    let fixed = |n: usize| -> Result<[u8; 8], Bad> {
        if b.len() != n {
            return Err(wrong());
        }
        let mut a = [0; 8];
        a[8 - n..].copy_from_slice(b);
        Ok(a)
    };
    let sign = |n: usize, a: [u8; 8]| {
        let v = i64::from_be_bytes(a);
        let shift = 64 - 8 * n as u32;
        (v << shift) >> shift
    };
    let natural = match (oid_, t) {
        (oid::INT8, _) | (oid::UNKNOWN_0, Type::Int) => {
            Value::Int(sign(8, fixed(8)?))
        }
        (oid::INT4, _) => Value::Int(sign(4, fixed(4)?)),
        (oid::INT2, _) => Value::Int(sign(2, fixed(2)?)),
        (oid::FLOAT8, _) | (oid::UNKNOWN_0, Type::Float) => {
            Value::Float(f64::from_bits(u64::from_be_bytes(fixed(8)?)))
        }
        (oid::FLOAT4, _) => {
            let a = fixed(4)?;
            let bits = u32::from_be_bytes([a[4], a[5], a[6], a[7]]);
            Value::Float(f64::from(f32::from_bits(bits)))
        }
        (oid::BOOL, _) | (oid::UNKNOWN_0, Type::Bool) => {
            if b.len() != 1 {
                return Err(wrong());
            }
            Value::Bool(b[0] != 0)
        }
        (oid::BYTEA, _) | (oid::UNKNOWN_0, Type::Bytes) => {
            Value::Bytes(b.to_vec())
        }
        (oid::TIMESTAMP | oid::TIMESTAMPTZ, _)
        | (oid::UNKNOWN_0, Type::Timestamp) => {
            Value::Timestamp(i64::from_be_bytes(fixed(8)?) + PG_EPOCH)
        }
        (oid::JSONB, _) | (oid::UNKNOWN_0, Type::Json)
            if b.first() == Some(&1) =>
        {
            let s = std::str::from_utf8(&b[1..]).map_err(|_| wrong())?;
            return from_text(s, Type::Json).and_then(|v| cast(v, t));
        }
        _ => {
            // text, varchar, json, unknown: the bytes are the text.
            let s = std::str::from_utf8(b).map_err(|_| wrong())?;
            return from_text(s, t);
        }
    };
    cast(natural, t)
}

/// A value of one type as the parameter's type, through its text.
fn cast(v: Value, t: Type) -> Result<Value, Bad> {
    let same = matches!(
        (&v, t),
        (Value::Int(_), Type::Int)
            | (Value::Float(_), Type::Float)
            | (Value::Bool(_), Type::Bool)
            | (Value::Bytes(_), Type::Bytes)
            | (Value::Timestamp(_), Type::Timestamp)
            | (Value::Json(_), Type::Json)
            | (Value::Text(_), Type::Text)
    );
    if same {
        return Ok(v);
    }
    from_text(&text(&v).unwrap_or_default(), t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_print_as_postgresql_prints_them() {
        for (x, want) in [
            (0.1, "0.1"),
            (1.0, "1"),
            (-2.5, "-2.5"),
            (1e15, "1e+15"),
            (123456789012345.0, "123456789012345"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (1.5e300, "1.5e+300"),
            (f64::INFINITY, "Infinity"),
        ] {
            assert_eq!(float_text(x), want);
        }
    }

    #[test]
    fn arguments_read_in_both_forms() {
        assert_eq!(from_text(" 42", Type::Int), Ok(Value::Int(42)));
        assert_eq!(from_text("yes", Type::Bool), Ok(Value::Bool(true)));
        assert!(from_text("1.5", Type::Int).is_err());
        let four = 4i32.to_be_bytes();
        assert_eq!(from_binary(&four, oid::INT4, Type::Int), Ok(Value::Int(4)));
        let neg = (-3i16).to_be_bytes();
        assert_eq!(from_binary(&neg, oid::INT2, Type::Int), Ok(Value::Int(-3)));
        assert_eq!(
            from_binary(&four, oid::INT4, Type::Float),
            Ok(Value::Float(4.0))
        );
        let ts = Value::Timestamp(PG_EPOCH + 5);
        assert_eq!(
            from_binary(&binary(&ts), oid::TIMESTAMP, Type::Timestamp),
            Ok(ts)
        );
        assert_eq!(
            from_text("\\x0aff", Type::Bytes),
            Ok(Value::Bytes(vec![10, 255]))
        );
    }
}
