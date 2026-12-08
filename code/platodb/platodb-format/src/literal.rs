//! Value literals as the CLI, the test vectors and (from chapter 9)
//! platodb assembly write them; the inverse of `Value`'s Display.
//!
//! ```text
//! NULL  true  false  42  -7  2.5  -0.0  1e300  nan  inf  -inf
//! 'text' (with '' for a quote, \xNN and \\ as escapes)
//! x'00ff' (bytes)  ts:1700000000000000 (timestamp, microseconds)
//! json'{"a": 1}' (a document, chapter 16: JSON text in a text literal)
//! desc:VALUE (a descending key component)  nocase:'Text' (folded)
//! ```
//! A word that is none of these is text, so `platodb kv get f.db alice`
//! needs no quotes.

use crate::key::Dir;
use crate::value::{Value, fold_nocase};

pub fn parse_value(s: &str) -> Result<Value, String> {
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "null" => return Ok(Value::Null),
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        "nan" | "inf" | "-inf" => {
            return Ok(Value::Float(lower.parse::<f64>().unwrap_or(f64::NAN)));
        }
        _ => {}
    }
    if let Some(t) = s.strip_prefix("ts:") {
        return t
            .parse::<i64>()
            .map(Value::Timestamp)
            .map_err(|_| format!("bad timestamp '{s}'"));
    }
    if let Some(q) = s.strip_prefix("json")
        && q.len() >= 2
        && q.starts_with('\'')
        && q.ends_with('\'')
    {
        let text = unquote(&q[1..q.len() - 1])?;
        return crate::json::parse(&text)
            .map(Value::Json)
            .map_err(|e| format!("bad json {s}: {}", e.what));
    }
    if let Some(h) = s.strip_prefix("x'").and_then(|r| r.strip_suffix('\'')) {
        return parse_hex(h)
            .map(Value::Bytes)
            .ok_or(format!("bad bytes {s}"));
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return unquote(&s[1..s.len() - 1]).map(Value::Text);
    }
    if let Ok(i) = s.parse::<i64>() {
        return Ok(Value::Int(i));
    }
    let numeric = s.starts_with(|c: char| c.is_ascii_digit() || c == '-')
        && s.contains(['.', 'e', 'E']);
    if numeric && let Ok(f) = s.parse::<f64>() {
        return Ok(Value::Float(f));
    }
    if s.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
        return Err(format!("bad number '{s}'"));
    }
    Ok(Value::Text(s.to_string()))
}

/// A key component: a value, optionally prefixed by `desc:` and/or
/// `nocase:` (in that order).
pub fn parse_key_part(s: &str) -> Result<(Value, Dir), String> {
    let (s, dir) = match s.strip_prefix("desc:") {
        Some(rest) => (rest, Dir::Desc),
        None => (s, Dir::Asc),
    };
    if let Some(rest) = s.strip_prefix("nocase:") {
        return match parse_value(rest)? {
            Value::Text(t) => Ok((Value::Text(fold_nocase(&t)), dir)),
            v => Err(format!("nocase applies to text, not {}", v.type_name())),
        };
    }
    Ok((parse_value(s)?, dir))
}

pub fn parse_hex(h: &str) -> Option<Vec<u8>> {
    let h: Vec<u8> = h.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !h.len().is_multiple_of(2) {
        return None;
    }
    h.chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}

fn unquote(body: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' if chars.next() == Some('\'') => out.push('\''),
            '\'' => return Err(format!("unescaped quote in '{body}'")),
            '\\' => match chars.next() {
                Some('\\') => out.push('\\'),
                Some('x') => {
                    let h: String = chars.by_ref().take(2).collect();
                    let b = u8::from_str_radix(&h, 16)
                        .ok()
                        .filter(|b| *b < 0x80)
                        .ok_or(format!("bad escape \\x{h}"))?;
                    out.push(b as char);
                }
                _ => return Err(format!("bad escape in '{body}'")),
            },
            c => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_parse_round_trip() {
        let values = [
            Value::Null,
            Value::Bool(true),
            Value::Int(-7),
            Value::Float(-0.0),
            Value::Float(1e300),
            Value::Float(f64::NEG_INFINITY),
            Value::Text("it's a\0b\\c".to_string()),
            Value::Bytes(vec![0, 0xff]),
            Value::Timestamp(-1),
            Value::Json(
                crate::json::parse(r#"{"a": "it's", "b": [1]}"#).unwrap(),
            ),
        ];
        for v in values {
            let back = parse_value(&v.to_string()).unwrap();
            assert_eq!(back, v, "{v}");
            assert_eq!(back.type_name(), v.type_name());
        }
        assert!(parse_value("nan").unwrap() == Value::Float(f64::NAN));
        assert_eq!(parse_value("alice"), Ok(Value::Text("alice".into())));
        assert!(parse_value("12abc").is_err());
    }

    #[test]
    fn key_parts() {
        assert_eq!(
            parse_key_part("desc:nocase:'Pune'"),
            Ok((Value::Text("pune".into()), Dir::Desc))
        );
        assert!(parse_key_part("nocase:42").is_err());
    }
}
