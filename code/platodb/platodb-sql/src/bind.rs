//! The binder: a tree of names and literals in, a tree of typed values
//! out. **Name resolution** finds what each name means: `users` is a
//! table in the catalog, `city` is its third column, `u.name` is the
//! column `name` of the table called `u` in this statement. Then every
//! expression gets a type, and where SQL allows mixing types the binder
//! writes the conversion down: `id = 7.5` compares a float, so `id` is
//! cast from int to float first, because the VM never converts behind a
//! program's back (spec 11.3).
//!
//! A string literal or a NULL has no type of its own; like PostgreSQL's
//! "unknown" literals, it takes the type its place needs: in `joined >
//! '2026-01-01'` the string is read as a timestamp, here, once. A
//! parameter gets its type the same way, from where it stands.

use crate::SqlError;
use crate::ast::{BinOp, Expr, Ident, Kind, Pos, TypeName, UnOp};
use crate::table::{Table, sql_type};
use platodb_format::Value;
use platodb_vm::op::Op;
use platodb_vm::program::Type;

/// An expression with every name resolved and every type known.
#[derive(Debug, Clone, PartialEq)]
pub enum TExpr {
    Const(Value, Type),
    /// Parameter `n`, from 0.
    Param(usize, Type),
    /// Column `n` of the table.
    Column(usize, Type),
    /// `neg`, `not`, `length`: one operand.
    Unary(Op, Box<TExpr>, Type),
    /// Arithmetic, comparison, `and`, `or`.
    Binary(Op, Box<TExpr>, Box<TExpr>, Type),
    /// `is_distinct`, then `not` if the flag is set.
    Distinct(Box<TExpr>, Box<TExpr>, bool),
    /// `e IS NULL`: not distinct from a NULL; with the flag, IS NOT NULL.
    IsNull(Box<TExpr>, bool),
    Cast(Box<TExpr>, Type),
    Now,
}

impl TExpr {
    pub fn ty(&self) -> Type {
        match self {
            TExpr::Const(_, t)
            | TExpr::Param(_, t)
            | TExpr::Column(_, t)
            | TExpr::Unary(_, _, t)
            | TExpr::Binary(_, _, _, t)
            | TExpr::Cast(_, t) => *t,
            TExpr::Distinct(..) | TExpr::IsNull(..) => Type::Bool,
            TExpr::Now => Type::Timestamp,
        }
    }

    /// Every column the expression reads.
    pub fn columns(&self, out: &mut Vec<usize>) {
        match self {
            TExpr::Column(c, _) if !out.contains(c) => out.push(*c),
            TExpr::Unary(_, a, _) | TExpr::Cast(a, _) | TExpr::IsNull(a, _) => {
                a.columns(out)
            }
            TExpr::Binary(_, a, b, _) | TExpr::Distinct(a, b, _) => {
                a.columns(out);
                b.columns(out);
            }
            _ => {}
        }
    }
}

/// The names a statement can see: its one table, called by its alias if
/// it has one, otherwise by its name.
pub struct Scope<'t> {
    pub table: Option<(&'t Table, String)>,
}

pub struct Binder<'t> {
    pub scope: Scope<'t>,
    /// The type of each parameter, once a use of it has said.
    pub params: Vec<Option<Type>>,
}

fn err(code: &'static str, msg: String, at: Pos) -> SqlError {
    SqlError::new(code, msg, at.0)
}

fn no_operator(l: Type, op: &str, r: Type, at: Pos) -> SqlError {
    let msg =
        format!("operator does not exist: {} {op} {}", l.name(), r.name());
    err("42883", msg, at)
}

/// The type both sides of `+` or `=` are brought to: the same type, or
/// float when one is an int and the other a float (PostgreSQL's implicit
/// cast from integer to double precision).
fn unify(a: Type, b: Type) -> Option<Type> {
    match (a, b) {
        _ if a == b => Some(a),
        (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
            Some(Type::Float)
        }
        _ => None,
    }
}

impl Binder<'_> {
    /// The type an expression has without any context, or None for one
    /// whose type its place decides (a string literal, NULL, a parameter,
    /// or an operation on only those).
    pub fn natural(&self, e: &Expr) -> Result<Option<Type>, SqlError> {
        Ok(match &e.kind {
            Kind::Null | Kind::Str(_) => None,
            // A parameter has the type an earlier use gave it, as in
            // PostgreSQL: `id = $1 AND name = $1` is then text = int.
            Kind::Param(n) => {
                self.params.get(*n as usize - 1).copied().flatten()
            }
            Kind::Bool(_) => Some(Type::Bool),
            Kind::Int(_) => Some(Type::Int),
            Kind::Float(_) => Some(Type::Float),
            Kind::Bytes(_) => Some(Type::Bytes),
            Kind::Typed(t, _) => Some(sql_type(t)?),
            Kind::Column(t, c) => Some(self.column(t.as_ref(), c)?.1),
            Kind::Unary(UnOp::Not, _) => Some(Type::Bool),
            Kind::Unary(_, a) => self.natural(a)?,
            Kind::Binary(op, a, b) if !op.is_comparison() && !logical(*op) => {
                match (self.natural(a)?, self.natural(b)?) {
                    (Some(x), Some(y)) => unify(x, y).or(Some(x)),
                    (x, y) => x.or(y),
                }
            }
            Kind::Binary(..) | Kind::IsNull(..) | Kind::IsDistinct(..) => {
                Some(Type::Bool)
            }
            Kind::Cast(_, t, _) => Some(sql_type(t)?),
            Kind::Call(f, _) => match f.name.as_str() {
                "length" => Some(Type::Int),
                "now" => Some(Type::Timestamp),
                _ => None,
            },
        })
    }

    /// Resolves a column name: its index in the table and its type.
    pub fn column(
        &self,
        qual: Option<&Ident>,
        c: &Ident,
    ) -> Result<(usize, Type), SqlError> {
        let Some((t, called)) = &self.scope.table else {
            return Err(match qual {
                Some(q) => missing_from(q),
                None => no_column(None, c),
            });
        };
        if let Some(q) = qual
            && q.name != *called
        {
            // PostgreSQL's two messages: the table's own name when an
            // alias hides it, and a name that is nowhere.
            return Err(if q.name == t.name {
                err(
                    "42P01",
                    format!(
                        "invalid reference to FROM-clause entry for \
                         table \"{}\"",
                        q.name
                    ),
                    q.pos,
                )
            } else {
                missing_from(q)
            });
        }
        t.columns
            .iter()
            .position(|x| x.name == c.name)
            .map(|i| (i, t.columns[i].ty))
            .ok_or_else(|| no_column(qual, c))
    }

    /// Binds `e` where a value of type `want` is expected, if anything
    /// is: literals with no type of their own take `want`.
    pub fn bind(
        &mut self,
        e: &Expr,
        want: Option<Type>,
    ) -> Result<TExpr, SqlError> {
        let at = e.pos;
        Ok(match &e.kind {
            Kind::Null => TExpr::Const(Value::Null, want.unwrap_or(Type::Text)),
            Kind::Str(s) => {
                let t = want.unwrap_or(Type::Text);
                TExpr::Const(literal(s, t, at)?, t)
            }
            Kind::Bool(b) => TExpr::Const(Value::Bool(*b), Type::Bool),
            Kind::Int(i) => TExpr::Const(Value::Int(*i), Type::Int),
            Kind::Float(x) => TExpr::Const(Value::Float(x.0), Type::Float),
            Kind::Bytes(b) => {
                TExpr::Const(Value::Bytes(b.clone()), Type::Bytes)
            }
            Kind::Typed(t, s) => {
                let ty = sql_type(t)?;
                TExpr::Const(literal(s, ty, at)?, ty)
            }
            Kind::Param(n) => {
                let i = *n as usize - 1;
                if self.params.len() <= i {
                    self.params.resize(i + 1, None);
                }
                // Typed by an earlier use: the caller converts or
                // reports the mismatch, as for any value of that type.
                let t = match (self.params[i], want) {
                    (Some(t), _) => t,
                    (None, Some(w)) => w,
                    (None, None) => return Err(undetermined(*n, at)),
                };
                self.params[i] = Some(t);
                TExpr::Param(i, t)
            }
            Kind::Column(q, c) => {
                let (i, t) = self.column(q.as_ref(), c)?;
                TExpr::Column(i, t)
            }
            Kind::Unary(UnOp::Not, a) => {
                let a = self.bind(a, Some(Type::Bool))?;
                TExpr::Unary(
                    Op::Not,
                    Box::new(must_bool(a, "NOT", at)?),
                    Type::Bool,
                )
            }
            Kind::Unary(op, a) => {
                let a = self.bind(a, want.filter(|t| numeric(*t)))?;
                let t = a.ty();
                if !numeric(t) {
                    let s = if *op == UnOp::Neg { "-" } else { "+" };
                    let msg =
                        format!("operator does not exist: {s} {}", t.name());
                    return Err(err("42883", msg, at));
                }
                match op {
                    UnOp::Plus => a,
                    _ => TExpr::Unary(Op::Neg, Box::new(a), t),
                }
            }
            Kind::Binary(op, a, b) if logical(*op) => {
                let name = if *op == BinOp::And { "AND" } else { "OR" };
                let a = must_bool(self.bind(a, Some(Type::Bool))?, name, at)?;
                let b = must_bool(self.bind(b, Some(Type::Bool))?, name, at)?;
                let o = if *op == BinOp::And { Op::And } else { Op::Or };
                TExpr::Binary(o, Box::new(a), Box::new(b), Type::Bool)
            }
            Kind::Binary(op, a, b) => {
                let (a, b, t) = self.pair(a, b, op.symbol(), at)?;
                let (o, ty) = match op {
                    BinOp::Eq => (Op::Eq, Type::Bool),
                    BinOp::Ne => (Op::Ne, Type::Bool),
                    BinOp::Lt => (Op::Lt, Type::Bool),
                    BinOp::Le => (Op::Le, Type::Bool),
                    BinOp::Gt => (Op::Gt, Type::Bool),
                    BinOp::Ge => (Op::Ge, Type::Bool),
                    BinOp::Add => (Op::Add, t),
                    BinOp::Sub => (Op::Sub, t),
                    BinOp::Mul => (Op::Mul, t),
                    BinOp::Div => (Op::Div, t),
                    _ => (Op::Rem, t),
                };
                // The machine adds ints or floats, and `rem` takes ints.
                let arith = ty != Type::Bool;
                if arith && !(numeric(t) && (o != Op::Rem || t == Type::Int)) {
                    return Err(no_operator(t, op.symbol(), t, at));
                }
                TExpr::Binary(o, Box::new(a), Box::new(b), ty)
            }
            Kind::IsNull(a, not) => {
                let a = self.bind(a, None)?;
                TExpr::IsNull(Box::new(a), *not)
            }
            Kind::IsDistinct(a, b, not) => {
                let (a, b, _) = self.pair(a, b, "IS DISTINCT FROM", at)?;
                TExpr::Distinct(Box::new(a), Box::new(b), *not)
            }
            Kind::Cast(a, t, _) => {
                let to = sql_type(t)?;
                self.cast(a, to, at)?
            }
            Kind::Call(f, args) => self.call(f, args, at)?,
        })
    }

    /// Both operands of a comparison or arithmetic, brought to one type.
    fn pair(
        &mut self,
        a: &Expr,
        b: &Expr,
        op: &str,
        at: Pos,
    ) -> Result<(TExpr, TExpr, Type), SqlError> {
        let (na, nb) = (self.natural(a)?, self.natural(b)?);
        let t = match (na, nb) {
            (Some(x), Some(y)) => {
                unify(x, y).ok_or_else(|| no_operator(x, op, y, at))?
            }
            (Some(x), None) | (None, Some(x)) => x,
            // Two literals with no type, as in NULL = NULL: text, as
            // PostgreSQL resolves unknowns that nothing constrains.
            (None, None) => Type::Text,
        };
        let a = coerce(self.bind(a, Some(t))?, t, at)?;
        let b = coerce(self.bind(b, Some(t))?, t, at)?;
        Ok((a, b, t))
    }

    fn cast(&mut self, a: &Expr, to: Type, at: Pos) -> Result<TExpr, SqlError> {
        // A literal with no type is read as the target type, here, the
        // way `'42'::int` is in PostgreSQL.
        if self.natural(a)?.is_none() {
            return self.bind(a, Some(to));
        }
        let e = self.bind(a, None)?;
        let from = e.ty();
        if from == to {
            return Ok(e);
        }
        if !platodb_vm::can_cast(from, to) {
            let msg =
                format!("cannot cast type {} to {}", from.name(), to.name());
            return Err(err("42846", msg, at));
        }
        fold(TExpr::Cast(Box::new(e), to), at)
    }

    fn call(
        &mut self,
        f: &Ident,
        args: &[Expr],
        at: Pos,
    ) -> Result<TExpr, SqlError> {
        let mut types = Vec::new();
        for a in args {
            types.push(self.natural(a)?);
        }
        match (f.name.as_str(), types.as_slice()) {
            ("now", []) => return Ok(TExpr::Now),
            ("length", [None | Some(Type::Text | Type::Bytes)]) => {
                let a = self.bind(&args[0], Some(Type::Text))?;
                return Ok(TExpr::Unary(Op::Length, Box::new(a), Type::Int));
            }
            _ => {}
        }
        let names: Vec<&str> = types
            .iter()
            .map(|t| t.map_or("unknown", Type::name))
            .collect();
        let msg =
            format!("function {}({}) does not exist", f.name, names.join(", "));
        Err(err("42883", msg, at))
    }
}

fn logical(op: BinOp) -> bool {
    matches!(op, BinOp::And | BinOp::Or)
}

fn numeric(t: Type) -> bool {
    matches!(t, Type::Int | Type::Float)
}

fn missing_from(q: &Ident) -> SqlError {
    err(
        "42P01",
        format!("missing FROM-clause entry for table \"{}\"", q.name),
        q.pos,
    )
}

fn no_column(qual: Option<&Ident>, c: &Ident) -> SqlError {
    let name = match qual {
        Some(q) => format!("{}.{}", q.name, c.name),
        None => format!("\"{}\"", c.name),
    };
    err("42703", format!("column {name} does not exist"), c.pos)
}

pub fn undetermined(n: u32, at: Pos) -> SqlError {
    err(
        "42P18",
        format!("could not determine data type of parameter ${n}"),
        at,
    )
}

fn must_bool(e: TExpr, what: &str, at: Pos) -> Result<TExpr, SqlError> {
    match e.ty() {
        Type::Bool => Ok(e),
        t => Err(err(
            "42804",
            format!(
                "argument of {what} must be type bool, not type {}",
                t.name()
            ),
            at,
        )),
    }
}

/// `e` as a value of type `to`: itself, or an int made a float (the one
/// conversion SQL makes without being asked).
pub fn coerce(e: TExpr, to: Type, at: Pos) -> Result<TExpr, SqlError> {
    match (e.ty(), to) {
        (f, t) if f == t => Ok(e),
        (Type::Int, Type::Float) => fold(TExpr::Cast(Box::new(e), to), at),
        (f, t) => Err(err(
            "42804",
            format!("expression is of type {}, not {}", f.name(), t.name()),
            at,
        )),
    }
}

/// A cast of a constant is done now, by the VM's own `cast`, so the
/// program loads the result: the same value a `cast` would compute.
fn fold(e: TExpr, at: Pos) -> Result<TExpr, SqlError> {
    match e {
        TExpr::Cast(inner, to) => match *inner {
            TExpr::Const(v, _) => match platodb_vm::cast(&v, to) {
                Ok(v) => Ok(TExpr::Const(v, to)),
                Err((code, msg)) => Err(err(code.unwrap_or("22000"), msg, at)),
            },
            inner => Ok(TExpr::Cast(Box::new(inner), to)),
        },
        e => Ok(e),
    }
}

/// A string literal read as a value of type `t` (PostgreSQL's input
/// functions, in their simplest form).
pub fn literal(s: &str, t: Type, at: Pos) -> Result<Value, SqlError> {
    let bad = |code: &'static str| {
        err(
            code,
            format!("invalid input syntax for type {}: \"{s}\"", t.name()),
            at,
        )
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
                return Err(err(
                    "22003",
                    format!("value \"{s}\" is out of range for type int"),
                    at,
                ));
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
        Type::Timestamp => Value::Timestamp(timestamp(v).map_err(|code| {
            if code == "22008" {
                err(
                    "22008",
                    format!("date/time field value out of range: \"{s}\""),
                    at,
                )
            } else {
                bad("22007")
            }
        })?),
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

/// The name of a type for a `TypeName` the binder made itself.
pub fn type_name(t: Type) -> TypeName {
    TypeName {
        name: t.name().to_string(),
        pos: Pos(0),
    }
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
