//! The instructions that compute one value from others (spec 11.2 to
//! 11.7): logic, comparison, arithmetic, casts and text. They read no
//! state, touch no store and ask no host, so each result depends on the
//! operands alone. This is the part of the machine that must give the
//! same bits on every build, and the conformance suite tests it hardest.

use crate::op::Op;
use crate::program::Type;
use platodb_format::Value;
use platodb_format::value::fold_nocase;
use std::cmp::Ordering;

/// An error before the interpreter attaches the failing instruction.
pub(crate) struct Fault {
    pub code: Option<&'static str>,
    pub msg: String,
}

pub(crate) fn fault(code: &'static str, msg: impl Into<String>) -> Fault {
    Fault {
        code: Some(code),
        msg: msg.into(),
    }
}

/// A bool operand of `and`, `or`, `not`: None is NULL, "unknown".
fn truth(op: Op, v: &Value) -> Result<Option<bool>, Fault> {
    match v {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        v => Err(fault(
            "42804",
            format!(
                "argument of {} must be bool, not {}",
                op.name(),
                v.type_name()
            ),
        )),
    }
}

/// Three-valued logic (spec 11.2). NULL means "unknown": false AND
/// unknown is false whatever the unknown is, true OR unknown is true;
/// every other mix with an unknown stays unknown.
pub(crate) fn logic(op: Op, a: &Value, b: &Value) -> Result<Value, Fault> {
    let (x, y) = (truth(op, a)?, truth(op, b)?);
    Ok(match (op, x, y) {
        (Op::And, Some(false), _) | (Op::And, _, Some(false)) => {
            Value::Bool(false)
        }
        (Op::Or, Some(true), _) | (Op::Or, _, Some(true)) => Value::Bool(true),
        // Both known: for and both are true, for or both are false.
        (_, Some(_), Some(_)) => Value::Bool(op == Op::And),
        _ => Value::Null,
    })
}

pub(crate) fn not(v: &Value) -> Result<Value, Fault> {
    Ok(match truth(Op::Not, v)? {
        Some(b) => Value::Bool(!b),
        None => Value::Null,
    })
}

/// NULL compared with anything is NULL; otherwise values compare in the
/// one order of spec 3.2.1, the order of keys (spec 11.3).
pub(crate) fn compare(op: Op, a: &Value, b: &Value) -> Value {
    if matches!(a, Value::Null) || matches!(b, Value::Null) {
        return Value::Null;
    }
    let o = a.key_cmp(b);
    Value::Bool(match op {
        Op::Eq => o == Ordering::Equal,
        Op::Ne => o != Ordering::Equal,
        Op::Lt => o == Ordering::Less,
        Op::Le => o != Ordering::Greater,
        Op::Gt => o == Ordering::Greater,
        _ => o != Ordering::Less,
    })
}

/// `is_distinct`: never NULL. Two NULLs are not distinct, a NULL and a
/// value are (SQL's IS DISTINCT FROM).
pub(crate) fn is_distinct(a: &Value, b: &Value) -> Value {
    Value::Bool(a.key_cmp(b) != Ordering::Equal)
}

fn symbol(op: Op) -> &'static str {
    match op {
        Op::Add => "+",
        Op::Sub | Op::Neg => "-",
        Op::Mul => "*",
        Op::Div => "/",
        _ => "%",
    }
}

fn no_operator(op: Op, a: &Value, b: &Value) -> Fault {
    let (a, s, b) = (a.type_name(), symbol(op), b.type_name());
    fault("42883", format!("operator does not exist: {a} {s} {b}"))
}

/// `add`, `sub`, `mul`, `div`, `rem` (spec 11.5): two ints or two
/// floats. The machine never converts one into the other behind the
/// program's back; a front end that wants 1 + 0.5 says `cast` first.
pub(crate) fn arith(op: Op, a: &Value, b: &Value) -> Result<Value, Fault> {
    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Int(x), Value::Int(y)) => int_arith(op, *x, *y).map(Value::Int),
        (Value::Float(x), Value::Float(y)) if op != Op::Rem => {
            float_arith(op, *x, *y).map(Value::Float)
        }
        _ => Err(no_operator(op, a, b)),
    }
}

/// 64-bit integers: an exact result or an error, never a wrapped number.
fn int_arith(op: Op, x: i64, y: i64) -> Result<i64, Fault> {
    if matches!(op, Op::Div | Op::Rem) && y == 0 {
        return Err(fault("22012", "division by zero"));
    }
    let r = match op {
        Op::Add => x.checked_add(y),
        Op::Sub => x.checked_sub(y),
        Op::Mul => x.checked_mul(y),
        // Truncates toward zero; None only for -2^63 / -1.
        Op::Div => x.checked_div(y),
        // The sign of the dividend. -2^63 % -1 is 0, though Rust's
        // checked_rem says None for it (PostgreSQL's int8mod: 0 too).
        _ => Some(x.checked_rem(y).unwrap_or(0)),
    };
    r.ok_or_else(|| fault("22003", "integer out of range"))
}

/// IEEE 754 binary64, one rounding per operation, with PostgreSQL's
/// checks (float.h, float8_pl to float8_div): a finite input that
/// overflows to infinity, a non-zero result that underflows to zero,
/// and division by zero are errors. Infinities and NaN that come in may
/// go out: inf - inf is NaN, as IEEE 754 says.
fn float_arith(op: Op, x: f64, y: f64) -> Result<f64, Fault> {
    if op == Op::Div && y == 0.0 && !x.is_nan() {
        return Err(fault("22012", "division by zero"));
    }
    let r = match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        Op::Mul => x * y,
        _ => x / y,
    };
    if r.is_infinite() && !x.is_infinite() && !y.is_infinite() {
        return Err(fault("22003", "value out of range: overflow"));
    }
    let underflow = match op {
        Op::Mul => x != 0.0 && y != 0.0,
        Op::Div => x != 0.0 && !y.is_infinite(),
        _ => false, // a sum is zero only when it is exactly zero
    };
    if r == 0.0 && underflow {
        return Err(fault("22003", "value out of range: underflow"));
    }
    Ok(r)
}

pub(crate) fn neg(v: &Value) -> Result<Value, Fault> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Int(x) => x
            .checked_neg()
            .map(Value::Int)
            .ok_or_else(|| fault("22003", "integer out of range")),
        // Flips the sign bit only: neg 0.0 is -0.0.
        Value::Float(x) => Ok(Value::Float(-x)),
        v => Err(fault(
            "42883",
            format!("operator does not exist: - {}", v.type_name()),
        )),
    }
}

/// `cast` (spec 11.6): the value converted to the type of the register
/// it goes to. Every rule here is exact or rounds one defined way.
pub(crate) fn cast(v: &Value, to: Type) -> Result<Value, Fault> {
    // Below 2^63 and at least -2^63, as PostgreSQL's FLOAT8_FITS_IN_INT64.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    Ok(match (v, to) {
        (Value::Null, _) => Value::Null,
        (v, t) if Type::of(v) == Some(t) => v.clone(),
        // Rounds to the nearest double, ties to even: 2^53 + 1 becomes
        // 2^53.
        (Value::Int(i), Type::Float) => Value::Float(*i as f64),
        // Rounds to the nearest integer, ties to even (PostgreSQL's
        // rint), then checks the range; NaN is out of every range.
        (Value::Float(f), Type::Int) => {
            let r = f.round_ties_even();
            if !(-LIMIT..LIMIT).contains(&r) {
                return Err(fault("22003", "integer out of range"));
            }
            Value::Int(r as i64)
        }
        (Value::Int(i), Type::Timestamp) => Value::Timestamp(*i),
        (Value::Timestamp(t), Type::Int) => Value::Int(*t),
        // The literal form (spec 7.1): a float in the fewest digits that
        // read back as the same double.
        (Value::Int(_) | Value::Float(_) | Value::Bool(_), Type::Text) => {
            Value::Text(v.to_string())
        }
        // Chapter 16: a document as JSON text, and as its encoding;
        // bytes become a document only if they are a valid encoding.
        (Value::Json(b), Type::Text) => Value::Text(
            platodb_format::json::to_text(b)
                .map_err(|e| fault("XX001", format!("json: {e}")))?,
        ),
        (Value::Json(b), Type::Bytes) => Value::Bytes(b.clone()),
        (Value::Bytes(b), Type::Json) => {
            platodb_format::json::validate(b).map_err(|e| {
                fault("22P03", format!("invalid json encoding: {e}"))
            })?;
            Value::Json(b.clone())
        }
        // Chapter 14: text to any type, by the type's input rules, the
        // same that read a literal (spec 11.6): '42' is 42, 'x' is an
        // error 22P02 that only the value decides.
        (Value::Text(s), t) => {
            return crate::input::parse(s, t)
                .map_err(|(code, msg)| fault(code, msg));
        }
        (v, t) => {
            let (from, to) = (v.type_name(), t.name());
            return Err(fault(
                "42846",
                format!("cannot cast type {from} to {to}"),
            ));
        }
    })
}

/// `length`: characters (Unicode scalar values) of text, bytes of bytes.
pub(crate) fn length(v: &Value) -> Result<Value, Fault> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Text(s) => Ok(Value::Int(s.chars().count() as i64)),
        Value::Bytes(b) => Ok(Value::Int(b.len() as i64)),
        v => Err(no_function("length", v)),
    }
}

/// `lower_ascii`: the NOCASE fold (spec 11.4): 'A' to 'Z' become 'a' to
/// 'z' and nothing else changes, on every platform and in every locale.
pub(crate) fn lower_ascii(v: &Value) -> Result<Value, Fault> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Text(s) => Ok(Value::Text(fold_nocase(s))),
        v => Err(no_function("lower_ascii", v)),
    }
}

fn no_function(name: &str, v: &Value) -> Fault {
    let t = v.type_name();
    fault("42883", format!("function {name}({t}) does not exist"))
}

/// `concat` (spec 11.7, chapter 14): SQL's `||`. Text after text, or
/// bytes after bytes; NULL if either is NULL, as in PostgreSQL.
pub(crate) fn concat(a: &Value, b: &Value) -> Result<Value, Fault> {
    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Text(x), Value::Text(y)) => Ok(Value::Text(format!("{x}{y}"))),
        (Value::Bytes(x), Value::Bytes(y)) => {
            Ok(Value::Bytes([x.as_slice(), y].concat()))
        }
        (a, b) => Err(no_op_named("||", a, b)),
    }
}

/// `starts_with` (chapter 14): whether `a` begins with `b`, for text or
/// bytes. On two keys it asks whether a key lies under a prefix: every
/// key whose first components are those of `b` starts with `b`'s bytes,
/// because components are prefix-free (spec 3.2.6).
pub(crate) fn starts_with(a: &Value, b: &Value) -> Result<Value, Fault> {
    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Text(x), Value::Text(y)) => Ok(Value::Bool(x.starts_with(y))),
        (Value::Bytes(x), Value::Bytes(y)) => Ok(Value::Bool(x.starts_with(y))),
        (a, b) => Err(no_op_named("starts_with", a, b)),
    }
}

/// `like` (spec 11.7): SQL's pattern match, case-sensitive, where `%`
/// is any run of characters, `_` is one character and a backslash makes
/// the next character plain, as in PostgreSQL's default.
pub(crate) fn like(a: &Value, b: &Value) -> Result<Value, Fault> {
    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::Text(s), Value::Text(p)) => {
            let s: Vec<char> = s.chars().collect();
            let p: Vec<char> = p.chars().collect();
            Ok(Value::Bool(like_match(&s, &p)))
        }
        (a, b) => Err(no_op_named("~~", a, b)),
    }
}

/// The match with one saved position for the last `%`: linear in most
/// patterns and never exponential, since a later `%` only moves on.
fn like_match(s: &[char], p: &[char]) -> bool {
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < s.len() {
        match p.get(j) {
            Some('%') => {
                star = Some((j, i));
                j += 1;
                continue;
            }
            Some('\\') if p.get(j + 1) == Some(&s[i]) => {
                i += 1;
                j += 2;
                continue;
            }
            Some('_') => {
                i += 1;
                j += 1;
                continue;
            }
            Some(&c) if c != '\\' && c == s[i] => {
                i += 1;
                j += 1;
                continue;
            }
            _ => {}
        }
        match star {
            Some((sj, si)) => {
                star = Some((sj, si + 1));
                j = sj + 1;
                i = si + 1;
            }
            None => return false,
        }
    }
    p[j..].iter().all(|&c| c == '%')
}

/// `desc_key` (spec 8.2.6, chapter 14): the key with every byte
/// inverted, which sorts in the opposite order. Every component of a key
/// is prefix-free, so the inverted bytes are a key whose components are
/// the same values, descending (spec 3.2.5).
pub(crate) fn desc_key(v: &Value) -> Result<Value, Fault> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Bytes(b) => Ok(Value::Bytes(b.iter().map(|x| !x).collect())),
        v => Err(no_function("desc_key", v)),
    }
}

fn no_op_named(op: &str, a: &Value, b: &Value) -> Fault {
    let (x, y) = (a.type_name(), b.type_name());
    fault("42883", format!("operator does not exist: {x} {op} {y}"))
}
