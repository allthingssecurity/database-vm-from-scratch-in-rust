//! Documents (chapter 16): JSON text (RFC 8259) and platodb's binary
//! encoding of it, the bytes a `json` value is stored and computed as
//! (spec 3.3). Text is for people; the encoding is for the machine.
//! Reading one field of a document must not mean parsing the whole
//! text, so every array and object starts with a table of offsets: the
//! reader jumps to element 7, or binary-searches the sorted keys of an
//! object, and skips everything else.
//!
//! ```text
//! value  = tag:u8 body
//! tag    = 0 null | 1 false | 2 true | 3 int | 4 float | 5 string
//!          | 6 array | 7 object
//! int    = zigzag varint (as in rows, spec 3.1)
//! float  = u64le, IEEE 754 bits; finite, never -0.0
//! string = length:varint, UTF-8 bytes
//! array  = count:varint, end:u32le * count, element * count
//! object = count:varint, end:u32le * count, (key value) * count
//! key    = length:varint, UTF-8 bytes; strictly ascending by bytes
//! ```
//!
//! `end` is where each element (or key and value) ends, counted from
//! the first element, so element i is the bytes from end[i-1] (0 for
//! the first) to end[i]. Every document has exactly one encoding: keys
//! sorted, a repeated key kept once (its last value, as PostgreSQL's
//! jsonb does), a JSON number with no fraction and no exponent that fits
//! in 64 bits an int, any other number a float. So two documents are
//! equal exactly when their bytes are.
//!
//! Like every decoder in this crate, `validate` and the readers never
//! panic on bytes from a file: they say what is wrong and where.

use crate::{FormatError, varint};
use std::fmt::Write;

pub const J_NULL: u8 = 0;
pub const J_FALSE: u8 = 1;
pub const J_TRUE: u8 = 2;
pub const J_INT: u8 = 3;
pub const J_FLOAT: u8 = 4;
pub const J_STRING: u8 = 5;
pub const J_ARRAY: u8 = 6;
pub const J_OBJECT: u8 = 7;

/// Spec 3.5: how deeply arrays and objects may nest. Deep enough for
/// any document people write; shallow enough that the recursive code
/// here never runs out of stack, even in WebAssembly's smaller one.
pub const MAX_DEPTH: usize = 100;

/// A document as a tree: what the text parser builds before encoding,
/// and what a few callers (tests, the generator) find easier to make.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    /// In any order, keys may repeat: `encode` sorts them and keeps the
    /// last value of a repeated key.
    Object(Vec<(String, Json)>),
}

/// One value of an encoded document, read without copying: a scalar, or
/// a container whose elements are found through its offsets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Node<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    Array(Container<'a>),
    Object(Container<'a>),
}

/// The offsets and the bytes of an array's elements or an object's
/// entries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Container<'a> {
    count: usize,
    ends: &'a [u8],
    data: &'a [u8],
}

fn bad(what: &'static str, offset: usize) -> FormatError {
    FormatError::BadJson { what, offset }
}

impl<'a> Container<'a> {
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn end(&self, i: usize) -> usize {
        let b = &self.ends[4 * i..4 * i + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
    }

    /// The bytes of element (or entry) `i`.
    fn slot(&self, i: usize) -> &'a [u8] {
        let start = if i == 0 { 0 } else { self.end(i - 1) };
        // `validate` proved start <= end <= data.len(); `get` keeps a
        // corrupt container from panicking all the same.
        self.data.get(start..self.end(i)).unwrap_or(&[])
    }

    /// The encoded value of array element `i`.
    pub fn element(&self, i: usize) -> Option<&'a [u8]> {
        (i < self.count).then(|| self.slot(i))
    }

    /// The key and the encoded value of object entry `i`.
    pub fn entry(&self, i: usize) -> Option<(&'a str, &'a [u8])> {
        if i >= self.count {
            return None;
        }
        let s = self.slot(i);
        let mut pos = 0;
        let n = varint::get(s, &mut pos).ok()? as usize;
        let k = s.get(pos..pos.checked_add(n)?)?;
        Some((std::str::from_utf8(k).ok()?, &s[pos + n..]))
    }

    /// The value under `key` in an object: a binary search over the
    /// sorted keys, touching log2(count) of them.
    pub fn find(&self, key: &str) -> Option<&'a [u8]> {
        let (mut lo, mut hi) = (0, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (k, v) = self.entry(mid)?;
            match k.as_bytes().cmp(key.as_bytes()) {
                std::cmp::Ordering::Equal => return Some(v),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }
}

/// Reads the value that `b` holds (exactly one, as `validate` checked).
/// A malformed encoding is an error, never a panic.
pub fn node(b: &[u8]) -> Result<Node<'_>, FormatError> {
    let Some(&tag) = b.first() else {
        return Err(bad("empty value", 0));
    };
    let mut pos = 1;
    Ok(match tag {
        J_NULL => Node::Null,
        J_FALSE => Node::Bool(false),
        J_TRUE => Node::Bool(true),
        J_INT => Node::Int(varint::unzigzag(varint::get(b, &mut pos)?)),
        J_FLOAT => {
            let f = b.get(1..9).ok_or(bad("short float", 1))?;
            let bits = u64::from_le_bytes(f.try_into().expect("8 bytes"));
            Node::Float(f64::from_bits(bits))
        }
        J_STRING => {
            let n = varint::get(b, &mut pos)? as usize;
            let s = b
                .get(pos..pos.saturating_add(n))
                .ok_or(bad("short string", pos))?;
            let s =
                std::str::from_utf8(s).map_err(|e| FormatError::BadUtf8 {
                    offset: pos + e.valid_up_to(),
                })?;
            Node::Str(s)
        }
        J_ARRAY | J_OBJECT => {
            let count = varint::get(b, &mut pos)? as usize;
            let table = count.checked_mul(4).ok_or(bad("count", 1))?;
            let ends = b
                .get(pos..pos.saturating_add(table))
                .ok_or(bad("short offsets", pos))?;
            let c = Container {
                count,
                ends,
                data: &b[pos + table..],
            };
            if tag == J_ARRAY {
                Node::Array(c)
            } else {
                Node::Object(c)
            }
        }
        _ => return Err(FormatError::BadTag { tag, offset: 0 }),
    })
}

/// Checks that `b` is exactly one well-formed value (spec 3.3): every
/// rule a reader relies on, so that `node` and `Container` can trust
/// what they read.
pub fn validate(b: &[u8]) -> Result<(), FormatError> {
    let end = check(b, 0, 0)?;
    if end != b.len() {
        return Err(FormatError::Trailing { offset: end });
    }
    Ok(())
}

/// Checks the value at `b[at..]`; returns where it ends.
fn check(b: &[u8], at: usize, depth: usize) -> Result<usize, FormatError> {
    let Some(&tag) = b.get(at) else {
        return Err(FormatError::Truncated {
            what: "json value",
            offset: at,
        });
    };
    let mut pos = at + 1;
    match tag {
        J_NULL | J_FALSE | J_TRUE => Ok(pos),
        J_INT => {
            varint::get(b, &mut pos)?;
            Ok(pos)
        }
        J_FLOAT => {
            let f = b.get(pos..pos + 8).ok_or(FormatError::Truncated {
                what: "json float",
                offset: pos,
            })?;
            let x = f64::from_le_bytes(f.try_into().expect("8 bytes"));
            // JSON has no NaN or infinity, and -0.0 is written 0.0 so
            // that equal documents have equal bytes.
            if !x.is_finite() || x.to_bits() == 1 << 63 {
                return Err(FormatError::NotCanonical {
                    what: "json float",
                    offset: pos,
                });
            }
            Ok(pos + 8)
        }
        J_STRING => string(b, pos).map(|(_, e)| e),
        J_ARRAY | J_OBJECT => {
            if depth >= MAX_DEPTH {
                return Err(FormatError::TooLarge {
                    what: "json nesting depth",
                    len: depth as u64 + 1,
                    max: MAX_DEPTH as u64,
                });
            }
            let count = varint::get(b, &mut pos)?;
            // Each element takes at least one byte, so a count beyond
            // the bytes left is a lie; checking it first keeps a hostile
            // count from making the loop below run long.
            if count > (b.len() - pos) as u64 / 5 {
                return Err(bad("count larger than the value", at + 1));
            }
            let count = count as usize;
            let data = pos + 4 * count;
            let mut prev_end = 0usize;
            let mut prev_key: Option<&[u8]> = None;
            for i in 0..count {
                let o = pos + 4 * i;
                let e = u32::from_le_bytes(
                    b[o..o + 4].try_into().expect("4 bytes"),
                ) as usize;
                let start = data + prev_end;
                let mut p = start;
                if tag == J_OBJECT {
                    let (k, after) = string(b, p)?;
                    if prev_key.is_some_and(|pk| pk >= k) {
                        return Err(bad("object keys out of order", p));
                    }
                    prev_key = Some(k);
                    p = after;
                }
                let v_end = check(b, p, depth + 1)?;
                if v_end != data + e {
                    return Err(bad("element offset", o));
                }
                prev_end = e;
            }
            Ok(data + prev_end)
        }
        _ => Err(FormatError::BadTag { tag, offset: at }),
    }
}

/// A length-prefixed UTF-8 string at `b[at..]`: its bytes and its end.
fn string(b: &[u8], at: usize) -> Result<(&[u8], usize), FormatError> {
    let mut pos = at;
    let n = varint::get(b, &mut pos)?;
    let n = usize::try_from(n).unwrap_or(usize::MAX);
    let s =
        b.get(pos..pos.saturating_add(n))
            .ok_or(FormatError::Truncated {
                what: "json string",
                offset: pos,
            })?;
    std::str::from_utf8(s).map_err(|e| FormatError::BadUtf8 {
        offset: pos + e.valid_up_to(),
    })?;
    Ok((s, pos + n))
}

/// The one encoding of a tree.
pub fn encode(j: &Json) -> Vec<u8> {
    let mut out = Vec::new();
    put(&mut out, j);
    out
}

fn put(out: &mut Vec<u8>, j: &Json) {
    match j {
        Json::Null => out.push(J_NULL),
        Json::Bool(false) => out.push(J_FALSE),
        Json::Bool(true) => out.push(J_TRUE),
        Json::Int(i) => {
            out.push(J_INT);
            varint::put(out, varint::zigzag(*i));
        }
        Json::Float(f) => {
            out.push(J_FLOAT);
            let f = if *f == 0.0 { 0.0 } else { *f };
            out.extend_from_slice(&f.to_bits().to_le_bytes());
        }
        Json::Str(s) => {
            out.push(J_STRING);
            put_str(out, s);
        }
        Json::Array(items) => {
            let parts: Vec<Vec<u8>> = items.iter().map(encode).collect();
            container(out, J_ARRAY, parts);
        }
        Json::Object(entries) => {
            // Sorted by key bytes; for a repeated key the last wins: a
            // stable sort keeps the input order among equal keys.
            let mut e: Vec<&(String, Json)> = entries.iter().collect();
            e.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            let mut parts: Vec<Vec<u8>> = Vec::with_capacity(e.len());
            for (i, (k, v)) in e.iter().enumerate() {
                if e.get(i + 1).is_some_and(|n| n.0 == *k) {
                    continue;
                }
                let mut p = Vec::new();
                put_str(&mut p, k);
                put(&mut p, v);
                parts.push(p);
            }
            container(out, J_OBJECT, parts);
        }
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    varint::put(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn container(out: &mut Vec<u8>, tag: u8, parts: Vec<Vec<u8>>) {
    out.push(tag);
    varint::put(out, parts.len() as u64);
    let mut end = 0u32;
    for p in &parts {
        end += p.len() as u32;
        out.extend_from_slice(&end.to_le_bytes());
    }
    for p in parts {
        out.extend_from_slice(&p);
    }
}

/// An array of encoded values (what JSON_QUERY's wrapper builds).
pub fn array_of(items: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    container(
        &mut out,
        J_ARRAY,
        items.iter().map(|i| i.to_vec()).collect(),
    );
    out
}

/// The tree of an encoded value.
pub fn decode(b: &[u8]) -> Result<Json, FormatError> {
    Ok(match node(b)? {
        Node::Null => Json::Null,
        Node::Bool(x) => Json::Bool(x),
        Node::Int(i) => Json::Int(i),
        Node::Float(f) => Json::Float(f),
        Node::Str(s) => Json::Str(s.to_string()),
        Node::Array(c) => {
            let mut v = Vec::with_capacity(c.len());
            for i in 0..c.len() {
                v.push(decode(c.element(i).ok_or(bad("element", 0))?)?);
            }
            Json::Array(v)
        }
        Node::Object(c) => {
            let mut v = Vec::with_capacity(c.len());
            for i in 0..c.len() {
                let (k, x) = c.entry(i).ok_or(bad("entry", 0))?;
                v.push((k.to_string(), decode(x)?));
            }
            Json::Object(v)
        }
    })
}

/// JSON text, as PostgreSQL's jsonb prints it: a space after each `:`
/// and `,`, keys in the encoding's order, numbers in the fewest digits
/// that read back the same.
pub fn to_text(b: &[u8]) -> Result<String, FormatError> {
    let mut out = String::new();
    write_text(&mut out, b)?;
    Ok(out)
}

fn write_text(out: &mut String, b: &[u8]) -> Result<(), FormatError> {
    match node(b)? {
        Node::Null => out.push_str("null"),
        Node::Bool(x) => out.push_str(if x { "true" } else { "false" }),
        Node::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Node::Float(f) => out.push_str(&float_text(f)),
        Node::Str(s) => quote(out, s),
        Node::Array(c) => {
            out.push('[');
            for i in 0..c.len() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_text(out, c.element(i).ok_or(bad("element", 0))?)?;
            }
            out.push(']');
        }
        Node::Object(c) => {
            out.push('{');
            for i in 0..c.len() {
                if i > 0 {
                    out.push_str(", ");
                }
                let (k, v) = c.entry(i).ok_or(bad("entry", 0))?;
                quote(out, k);
                out.push_str(": ");
                write_text(out, v)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

/// A float as JSON text: Rust's shortest round-trip form, which is the
/// same on every platform ("30.0", "0.1", "1e300").
pub fn float_text(f: f64) -> String {
    format!("{f:?}")
}

/// A JSON string literal: `"`, `\` and control characters escaped,
/// everything else as it is (JSON text is UTF-8).
pub fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Why JSON text could not be read, and the byte it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextError {
    pub what: String,
    pub offset: usize,
}

/// Parses JSON text (RFC 8259) into its encoding.
pub fn parse(text: &str) -> Result<Vec<u8>, TextError> {
    parse_tree(text).map(|j| encode(&j))
}

/// Parses JSON text into a tree.
pub fn parse_tree(text: &str) -> Result<Json, TextError> {
    let mut p = Parser {
        s: text.as_bytes(),
        pos: 0,
    };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    if p.pos < p.s.len() {
        return Err(p.unexpected());
    }
    Ok(v)
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn err(&self, what: impl Into<String>) -> TextError {
        TextError {
            what: what.into(),
            offset: self.pos,
        }
    }

    fn unexpected(&self) -> TextError {
        match self.s.get(self.pos) {
            None => self.err("the text ends too early"),
            Some(_) => {
                // The whole character, which may be more than one byte.
                let rest = &self.s[self.pos..];
                let n = (1..=rest.len().min(4))
                    .find(|&n| std::str::from_utf8(&rest[..n]).is_ok())
                    .unwrap_or(1);
                let c = String::from_utf8_lossy(&rest[..n]).into_owned();
                self.err(format!("unexpected \"{c}\""))
            }
        }
    }

    fn ws(&mut self) {
        while matches!(self.s.get(self.pos), Some(b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.pos += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.s.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, TextError> {
        match self.s.get(self.pos) {
            Some(b'{' | b'[') if depth >= MAX_DEPTH => Err(self.err(format!(
                "documents nest at most {MAX_DEPTH} levels deep"
            ))),
            Some(b'{') => {
                self.pos += 1;
                let mut entries = Vec::new();
                self.ws();
                if self.eat(b'}') {
                    return Ok(Json::Object(entries));
                }
                loop {
                    self.ws();
                    if self.s.get(self.pos) != Some(&b'"') {
                        return Err(self.unexpected());
                    }
                    let k = self.string()?;
                    self.ws();
                    if !self.eat(b':') {
                        return Err(self.unexpected());
                    }
                    self.ws();
                    let v = self.value(depth + 1)?;
                    entries.push((k, v));
                    self.ws();
                    if self.eat(b',') {
                        continue;
                    }
                    if self.eat(b'}') {
                        return Ok(Json::Object(entries));
                    }
                    return Err(self.unexpected());
                }
            }
            Some(b'[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.ws();
                if self.eat(b']') {
                    return Ok(Json::Array(items));
                }
                loop {
                    self.ws();
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat(b',') {
                        continue;
                    }
                    if self.eat(b']') {
                        return Ok(Json::Array(items));
                    }
                    return Err(self.unexpected());
                }
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.unexpected()),
        }
    }

    fn word(&mut self, w: &str, v: Json) -> Result<Json, TextError> {
        if self.s[self.pos..].starts_with(w.as_bytes()) {
            self.pos += w.len();
            Ok(v)
        } else {
            Err(self.unexpected())
        }
    }

    /// RFC 8259's number: `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]?
    /// [0-9]+)?`.
    fn number(&mut self) -> Result<Json, TextError> {
        let start = self.pos;
        let digits = |p: &mut Self| {
            let s = p.pos;
            while p.s.get(p.pos).is_some_and(u8::is_ascii_digit) {
                p.pos += 1;
            }
            p.pos - s
        };
        self.eat(b'-');
        match self.s.get(self.pos) {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return Err(self.unexpected()),
        }
        let mut int = true;
        if self.eat(b'.') {
            int = false;
            if digits(self) == 0 {
                return Err(self.unexpected());
            }
        }
        if matches!(self.s.get(self.pos), Some(b'e' | b'E')) {
            int = false;
            self.pos += 1;
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if digits(self) == 0 {
                return Err(self.unexpected());
            }
        }
        let text = std::str::from_utf8(&self.s[start..self.pos])
            .expect("ASCII digits");
        if int && let Ok(i) = text.parse::<i64>() {
            return Ok(Json::Int(i));
        }
        // Rust's parse rounds to the nearest double, the same on every
        // platform. A number beyond the doubles has no encoding.
        let f: f64 = text.parse().map_err(|_| self.err("bad number"))?;
        if !f.is_finite() {
            return Err(TextError {
                what: format!("number {text} is out of range"),
                offset: start,
            });
        }
        Ok(Json::Float(f))
    }

    fn hex4(&mut self) -> Result<u32, TextError> {
        let h = self
            .s
            .get(self.pos..self.pos + 4)
            .and_then(|h| std::str::from_utf8(h).ok())
            .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| {
                self.err("\"\\u\" must be followed by four hex digits")
            })?;
        self.pos += 4;
        Ok(u32::from_str_radix(h, 16).expect("hex digits"))
    }

    fn string(&mut self) -> Result<String, TextError> {
        self.pos += 1; // the opening quote
        let mut out = String::new();
        loop {
            let start = self.pos;
            while let Some(&c) = self.s.get(self.pos) {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.pos += 1;
            }
            // A Rust str is UTF-8, so any slice between ASCII bytes is.
            out.push_str(
                std::str::from_utf8(&self.s[start..self.pos])
                    .expect("cut at ASCII"),
            );
            match self.s.get(self.pos) {
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    let c = match self.s.get(self.pos) {
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            self.pos += 1;
                            let at = self.pos;
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                if !self.s[self.pos..].starts_with(b"\\u") {
                                    return Err(TextError {
                                        what: "a high surrogate must be \
                                               followed by a low one"
                                            .into(),
                                        offset: at,
                                    });
                                }
                                self.pos += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err(TextError {
                                        what: "a high surrogate must be \
                                               followed by a low one"
                                            .into(),
                                        offset: at,
                                    });
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            // A lone low surrogate, or \u0000: no Unicode
                            // scalar value; PostgreSQL refuses both too.
                            let ch = char::from_u32(cp)
                                .filter(|c| *c != '\0')
                                .ok_or(TextError {
                                    what: format!(
                                        "\\u{cp:04x} is not a character a \
                                         document may hold"
                                    ),
                                    offset: at,
                                })?;
                            out.push(ch);
                            continue;
                        }
                        _ => return Err(self.err("bad escape")),
                    };
                    self.pos += 1;
                    out.push(c);
                }
                Some(_) => {
                    return Err(self.err("a control character in a string"));
                }
                None => return Err(self.err("the text ends in a string")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(text: &str) -> String {
        to_text(&parse(text).unwrap()).unwrap()
    }

    #[test]
    fn text_round_trip_and_canonical_form() {
        assert_eq!(
            round(r#"{"bio":"hi","age":30, "x": [1, 2.5, -0.0, 1e3]}"#),
            r#"{"age": 30, "bio": "hi", "x": [1, 2.5, 0.0, 1000.0]}"#
        );
        // A repeated key: the last one wins, as in PostgreSQL's jsonb.
        assert_eq!(round(r#"{"a": 1, "a": 2}"#), r#"{"a": 2}"#);
        assert_eq!(round(r#""\u00e9\ud83d\ude00\n""#), "\"é😀\\n\"");
        assert_eq!(round("9223372036854775808"), "9.223372036854776e18");
        for bad in ["", "{", "[1,]", "01", "1.", "tru", "\"\\ud800\"", "1e999"]
        {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn layout_of_a_small_object() {
        let b = parse(r#"{"bio": "hi", "age": 30}"#).unwrap();
        assert_eq!(
            b,
            [
                7, 2, // object, 2 entries
                6, 0, 0, 0, 14, 0, 0, 0, // ends: 6, 14
                3, b'a', b'g', b'e', 3, 60, // "age": int 30 (zigzag 60)
                3, b'b', b'i', b'o', 5, 2, b'h', b'i', // "bio": "hi"
            ]
        );
        let Node::Object(o) = node(&b).unwrap() else {
            panic!()
        };
        assert_eq!(node(o.find("bio").unwrap()).unwrap(), Node::Str("hi"));
        assert_eq!(o.find("city"), None);
    }

    #[test]
    fn validate_refuses_what_encode_never_writes() {
        let good = parse(r#"{"a": [1, {"b": null}], "c": "d"}"#).unwrap();
        validate(&good).unwrap();
        // Every truncation and every single-byte change is either
        // refused or still a valid value: never a panic.
        for n in 0..good.len() {
            assert!(validate(&good[..n]).is_err());
            for x in [0u8, 1, 7, 0x7f, 0x80, 0xff] {
                let mut b = good.clone();
                b[n] = x;
                if validate(&b).is_ok() {
                    to_text(&b).unwrap();
                }
            }
        }
        // Keys out of order, and a NaN.
        assert!(
            validate(&[7, 2, 2, 0, 0, 0, 4, 0, 0, 0, 1, b'b', 0, 1, b'a', 0])
                .is_err()
        );
        let mut nan = vec![J_FLOAT];
        nan.extend_from_slice(&f64::NAN.to_bits().to_le_bytes());
        assert!(validate(&nan).is_err());
    }

    #[test]
    fn depth_is_limited() {
        let deep = "[".repeat(MAX_DEPTH) + &"]".repeat(MAX_DEPTH);
        assert!(parse(&deep).is_ok());
        let deeper = "[".repeat(MAX_DEPTH + 1) + &"]".repeat(MAX_DEPTH + 1);
        assert!(parse(&deeper).is_err());
    }
}
