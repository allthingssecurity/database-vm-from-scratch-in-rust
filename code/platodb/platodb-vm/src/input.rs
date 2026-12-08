//! Text read as a value of a type: PostgreSQL's input functions in
//! their simplest form (spec 11.6). Chapter 13's binder read string
//! literals with these rules when a statement compiled; chapter 14 moves
//! them here, because `cast` from text applies the same rules at run
//! time to text a program reads from a row. One function for both, so a
//! literal folded by the compiler and a value cast by the machine cannot
//! be read two ways.

use crate::program::Type;
use platodb_format::Value;

/// `s` as a value of type `t`, or the SQLSTATE and message of the
/// error: 22P02 for text that is not a number or a boolean, 22003 for an
/// integer out of range, 22007 and 22008 for timestamps.
pub fn parse(s: &str, t: Type) -> Result<Value, (&'static str, String)> {
    let bad = |code: &'static str| {
        let msg =
            format!("invalid input syntax for type {}: \"{s}\"", t.name());
        (code, msg)
    };
    let v = s.trim();
    Ok(match t {
        Type::Text => Value::Text(s.to_string()),
        Type::Int => match v.parse::<i64>() {
            Ok(i) => Value::Int(i),
            Err(_)
                if !v.is_empty()
                    && v.trim_start_matches('-')
                        .bytes()
                        .all(|c| c.is_ascii_digit()) =>
            {
                let msg = format!("value \"{s}\" is out of range for type int");
                return Err(("22003", msg));
            }
            Err(_) => return Err(bad("22P02")),
        },
        Type::Float => match v.to_ascii_lowercase().as_str() {
            "nan" => Value::Float(f64::NAN),
            "infinity" | "inf" => Value::Float(f64::INFINITY),
            "-infinity" | "-inf" => Value::Float(f64::NEG_INFINITY),
            _ => Value::Float(v.parse::<f64>().map_err(|_| bad("22P02"))?),
        },
        Type::Bool => match v.to_ascii_lowercase().as_str() {
            "t" | "true" | "yes" | "on" | "1" => Value::Bool(true),
            "f" | "false" | "no" | "off" | "0" => Value::Bool(false),
            _ => return Err(bad("22P02")),
        },
        Type::Bytes => match v.strip_prefix("\\x") {
            Some(h) => Value::Bytes(
                platodb_format::literal::parse_hex(h)
                    .ok_or_else(|| bad("22P02"))?,
            ),
            None => Value::Bytes(s.as_bytes().to_vec()),
        },
        // Chapter 16: JSON text (RFC 8259), kept as its encoding.
        Type::Json => match platodb_format::json::parse(s) {
            Ok(b) => Value::Json(b),
            Err(e) => {
                let msg = format!(
                    "invalid input syntax for type json: {} at offset {}",
                    e.what, e.offset
                );
                return Err(("22P02", msg));
            }
        },
        Type::Timestamp => match timestamp(v) {
            Ok(t) => Value::Timestamp(t),
            Err("22008") => {
                let msg =
                    format!("date/time field value out of range: \"{s}\"");
                return Err(("22008", msg));
            }
            Err(_) => return Err(bad("22007")),
        },
    })
}

/// `YYYY-MM-DD[ HH:MM[:SS[.ffffff]]]` (or a `T` between date and time),
/// without a time zone, to microseconds since 1970-01-01 00:00:00. The
/// error is the SQLSTATE: 22007 for a malformed text, 22008 for a field
/// out of range (month 13, February 30).
pub fn timestamp(s: &str) -> Result<i64, &'static str> {
    let (date, time) = match s.split_once([' ', 'T']) {
        Some((d, t)) => (d, Some(t.trim())),
        None => (s, None),
    };
    let num = |p: &str, len: std::ops::RangeInclusive<usize>| {
        if len.contains(&p.len()) && p.bytes().all(|c| c.is_ascii_digit()) {
            p.parse::<i64>().map_err(|_| "22007")
        } else {
            Err("22007")
        }
    };
    let d: Vec<&str> = date.split('-').collect();
    let [y, m, dd] = d.as_slice() else {
        return Err("22007");
    };
    let (y, m, dd) = (num(y, 4..=4)?, num(m, 1..=2)?, num(dd, 1..=2)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&m) || dd < 1 || dd > days_in[m as usize - 1] {
        return Err("22008");
    }
    let mut micros = 0i64;
    if let Some(t) = time {
        let (hms, frac) = match t.split_once('.') {
            Some((a, b)) => (a, Some(b)),
            None => (t, None),
        };
        let parts: Vec<&str> = hms.split(':').collect();
        let (h, mi, sec) = match parts.as_slice() {
            [h, mi] => (num(h, 1..=2)?, num(mi, 2..=2)?, 0),
            [h, mi, sec] => (num(h, 1..=2)?, num(mi, 2..=2)?, num(sec, 2..=2)?),
            _ => return Err("22007"),
        };
        if h > 23 || mi > 59 || sec > 59 {
            return Err("22008");
        }
        let f = match frac {
            Some(f) => {
                let n = num(f, 1..=6)?;
                n * 10i64.pow(6 - f.len() as u32)
            }
            None => 0,
        };
        micros = ((h * 60 + mi) * 60 + sec) * 1_000_000 + f;
    }
    Ok(days_from_civil(y, m, dd) * 86_400_000_000 + micros)
}

/// Days since 1970-01-01 of a date in the proleptic Gregorian calendar
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_from_text() {
        assert_eq!(timestamp("1970-01-01"), Ok(0));
        // 2026-12-02T00:00:00Z, the conformance suite's clock.
        assert_eq!(timestamp("2026-12-02 00:00:00"), Ok(1_796_169_600_000_000));
        assert_eq!(
            timestamp("2026-12-02T00:00:00.5"),
            Ok(1_796_169_600_500_000)
        );
        assert_eq!(timestamp("2024-02-29"), Ok(1_709_164_800_000_000));
        assert_eq!(timestamp("2026-02-29"), Err("22008"));
        assert_eq!(timestamp("2026-13-01"), Err("22008"));
        assert_eq!(timestamp("yesterday"), Err("22007"));
    }
}
