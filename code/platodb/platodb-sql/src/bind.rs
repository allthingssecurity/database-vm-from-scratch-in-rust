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
    /// Column `n` of the statement's tables: the first table's columns
    /// are 0, 1, ..., the second's follow them (chapter 15), and so on.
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
    /// Chapter 14: aggregate `n` of the query's list (`Binder::aggs`),
    /// whose value is ready when a group ends.
    Agg(usize, Type),
    /// The value of GROUP BY expression `n` for the current group.
    Group(usize, Type),
    /// Chapter 16: JSON_VALUE, JSON_QUERY or JSON_EXISTS (`json.rs`).
    Json(Box<JsonExpr>),
}

/// A SQL/JSON query function, bound (chapter 16).
#[derive(Debug, Clone, PartialEq)]
pub struct JsonExpr {
    pub func: crate::ast::JsonFunc,
    pub wrapper: crate::ast::Wrapper,
    /// The document: an expression of type json.
    pub doc: TExpr,
    /// The path's canonical text, and its mode.
    pub path: String,
    pub strict: bool,
    pub ty: Type,
    /// The value when the path finds no item; None for NULL.
    pub on_empty: Option<TExpr>,
    pub on_error: OnError,
}

/// What a SQL/JSON function does on an error.
#[derive(Debug, Clone, PartialEq)]
pub enum OnError {
    Null,
    Error,
    Value(TExpr),
}

/// The aggregate functions (spec 13.4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggFn {
    CountStar,
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

/// One aggregate of a query: its function, its argument (None for
/// count(*)), and the type of its result.
#[derive(Debug, Clone, PartialEq)]
pub struct AggDef {
    pub f: AggFn,
    pub arg: Option<TExpr>,
    pub ty: Type,
}

impl TExpr {
    pub fn ty(&self) -> Type {
        match self {
            TExpr::Const(_, t)
            | TExpr::Param(_, t)
            | TExpr::Column(_, t)
            | TExpr::Unary(_, _, t)
            | TExpr::Binary(_, _, _, t)
            | TExpr::Cast(_, t)
            | TExpr::Agg(_, t)
            | TExpr::Group(_, t) => *t,
            TExpr::Distinct(..) | TExpr::IsNull(..) => Type::Bool,
            TExpr::Now => Type::Timestamp,
            TExpr::Json(j) => j.ty,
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
            TExpr::Json(j) => {
                j.doc.columns(out);
                for e in j.defaults() {
                    e.columns(out);
                }
            }
            _ => {}
        }
    }

    /// The expression with every subtree equal to a GROUP BY expression
    /// replaced by a reference to it (chapter 14).
    pub fn grouped(self, groups: &[TExpr]) -> TExpr {
        if let Some(i) = groups.iter().position(|g| *g == self) {
            return TExpr::Group(i, self.ty());
        }
        let g = |e: Box<TExpr>| Box::new(e.grouped(groups));
        match self {
            TExpr::Unary(op, a, t) => TExpr::Unary(op, g(a), t),
            TExpr::Binary(op, a, b, t) => TExpr::Binary(op, g(a), g(b), t),
            TExpr::Distinct(a, b, n) => TExpr::Distinct(g(a), g(b), n),
            TExpr::IsNull(a, n) => TExpr::IsNull(g(a), n),
            TExpr::Cast(a, t) => TExpr::Cast(g(a), t),
            TExpr::Json(mut j) => {
                j.doc = j.doc.grouped(groups);
                TExpr::Json(j)
            }
            e => e,
        }
    }

    /// Every subtree, this one first (chapter 16's rewrite of paths
    /// into virtual columns walks trees with it).
    pub fn map(self, f: &mut dyn FnMut(TExpr) -> TExpr) -> TExpr {
        let e = f(self);
        let mut m = |e: Box<TExpr>| Box::new(e.map(f));
        match e {
            TExpr::Unary(op, a, t) => TExpr::Unary(op, m(a), t),
            TExpr::Binary(op, a, b, t) => {
                let a = m(a);
                TExpr::Binary(op, a, m(b), t)
            }
            TExpr::Distinct(a, b, n) => {
                let a = m(a);
                TExpr::Distinct(a, m(b), n)
            }
            TExpr::IsNull(a, n) => TExpr::IsNull(m(a), n),
            TExpr::Cast(a, t) => TExpr::Cast(m(a), t),
            TExpr::Json(mut j) => {
                j.doc = j.doc.map(f);
                TExpr::Json(j)
            }
            e => e,
        }
    }
}

impl JsonExpr {
    /// The DEFAULT expressions of ON EMPTY and ON ERROR.
    pub fn defaults(&self) -> Vec<&TExpr> {
        let mut v: Vec<&TExpr> = self.on_empty.iter().collect();
        if let OnError::Value(e) = &self.on_error {
            v.push(e);
        }
        v
    }
}

/// The names a statement can see: its tables, each called by its alias
/// if it has one, otherwise by its name, with the number of its first
/// column (chapter 15: a join's columns are numbered across its tables).
pub struct Scope<'t> {
    pub tables: Vec<(&'t Table, String, usize)>,
}

impl<'t> Scope<'t> {
    pub fn none() -> Scope<'t> {
        Scope { tables: Vec::new() }
    }

    /// One table, as chapters 13 and 14 had it.
    pub fn one(t: &'t Table, called: String) -> Scope<'t> {
        Scope {
            tables: vec![(t, called, 0)],
        }
    }

    /// The table a column number belongs to, and the column's number
    /// in that table.
    pub fn owner(&self, col: usize) -> Option<(usize, usize)> {
        self.tables
            .iter()
            .enumerate()
            .rev()
            .find(|(_, (_, _, base))| col >= *base)
            .map(|(i, (_, _, base))| (i, col - base))
    }
}

pub struct Binder<'t> {
    pub scope: Scope<'t>,
    /// The type of each parameter, once a use of it has said.
    pub params: Vec<Option<Type>>,
    /// The aggregates bound so far, where aggregates are allowed (the
    /// items, HAVING and ORDER BY of a query); None elsewhere, with the
    /// clause's name for the error.
    pub aggs: Result<Vec<AggDef>, &'static str>,
    /// Inside an aggregate's argument: another one there is an error.
    pub in_agg: bool,
}

impl<'t> Binder<'t> {
    pub fn new(scope: Scope<'t>) -> Binder<'t> {
        Binder {
            scope,
            params: Vec::new(),
            aggs: Err("this context"),
            in_agg: false,
        }
    }
}

/// The aggregate functions by name.
pub fn agg_fn(name: &str) -> Option<AggFn> {
    Some(match name {
        "count" => AggFn::Count,
        "sum" => AggFn::Sum,
        "avg" => AggFn::Avg,
        "min" => AggFn::Min,
        "max" => AggFn::Max,
        _ => return None,
    })
}

/// Does the expression call an aggregate (outside a nested query)?
pub fn has_agg(e: &Expr) -> bool {
    match &e.kind {
        Kind::CountStar => true,
        Kind::Call(f, args) => {
            agg_fn(&f.name).is_some() || args.iter().any(has_agg)
        }
        Kind::Unary(_, a) | Kind::IsNull(a, _) | Kind::Cast(a, _, _) => {
            has_agg(a)
        }
        Kind::Binary(_, a, b)
        | Kind::IsDistinct(a, b, _)
        | Kind::Like(a, b, _) => has_agg(a) || has_agg(b),
        Kind::Between(a, b, c, _) => has_agg(a) || has_agg(b) || has_agg(c),
        Kind::In(a, l, _) => has_agg(a) || l.iter().any(has_agg),
        _ => false,
    }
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
            Kind::Binary(BinOp::Concat, a, b) => {
                match (self.natural(a)?, self.natural(b)?) {
                    (Some(Type::Bytes), Some(Type::Bytes) | None)
                    | (None, Some(Type::Bytes)) => Some(Type::Bytes),
                    _ => Some(Type::Text),
                }
            }
            Kind::CountStar => Some(Type::Int),
            Kind::Between(..) | Kind::In(..) | Kind::Like(..) => {
                Some(Type::Bool)
            }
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
            Kind::Json(j) => Some(crate::json::natural(j)?),
            Kind::Call(f, args) => match f.name.as_str() {
                "length" | "count" => Some(Type::Int),
                "now" => Some(Type::Timestamp),
                "avg" => Some(Type::Float),
                "sum" | "min" | "max" if args.len() == 1 => {
                    self.natural(&args[0])?
                }
                _ => None,
            },
        })
    }

    /// Resolves a column name: its number and its type. A name in more
    /// than one table must be qualified (42702, PostgreSQL's message).
    pub fn column(
        &self,
        qual: Option<&Ident>,
        c: &Ident,
    ) -> Result<(usize, Type), SqlError> {
        if self.scope.tables.is_empty() {
            return Err(match qual {
                Some(q) => missing_from(q),
                None => no_column(None, c),
            });
        }
        let find = |t: &Table| t.columns.iter().position(|x| x.name == c.name);
        if let Some(q) = qual {
            let Some((t, _, base)) = self
                .scope
                .tables
                .iter()
                .find(|(_, called, _)| *called == q.name)
            else {
                // PostgreSQL's two messages: the table's own name when an
                // alias hides it, and a name that is nowhere.
                let hidden =
                    self.scope.tables.iter().any(|(t, _, _)| t.name == q.name);
                return Err(if hidden {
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
            };
            return find(t)
                .map(|i| (base + i, t.columns[i].ty))
                .ok_or_else(|| no_column(qual, c));
        }
        let mut found = None;
        for (t, _, base) in &self.scope.tables {
            if let Some(i) = find(t) {
                if found.is_some() {
                    return Err(err(
                        "42702",
                        format!("column reference \"{}\" is ambiguous", c.name),
                        c.pos,
                    ));
                }
                found = Some((base + i, t.columns[i].ty));
            }
        }
        found.ok_or_else(|| no_column(qual, c))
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
            Kind::Binary(BinOp::Concat, a, b) => self.concat(a, b, at)?,
            Kind::CountStar => self.aggregate(AggFn::CountStar, None, at)?,
            // BETWEEN and IN are written in the comparisons they stand
            // for, and bound as those (PostgreSQL rewrites them the same
            // way): e >= lo AND e <= hi; e = a OR e = b OR ...
            Kind::Between(e, lo, hi, not) => {
                let x = |k| Box::new(Expr { kind: k, pos: at });
                let ge = x(Kind::Binary(BinOp::Ge, e.clone(), lo.clone()));
                let le = x(Kind::Binary(BinOp::Le, e.clone(), hi.clone()));
                let both = Expr {
                    kind: Kind::Binary(BinOp::And, ge, le),
                    pos: at,
                };
                self.bind(&negated(both, *not), want)?
            }
            Kind::In(e, list, not) => {
                let mut any: Option<Expr> = None;
                for v in list {
                    let eq = Expr {
                        kind: Kind::Binary(
                            BinOp::Eq,
                            e.clone(),
                            Box::new(v.clone()),
                        ),
                        pos: at,
                    };
                    any = Some(match any {
                        None => eq,
                        Some(a) => Expr {
                            kind: Kind::Binary(
                                BinOp::Or,
                                Box::new(a),
                                Box::new(eq),
                            ),
                            pos: at,
                        },
                    });
                }
                let any = any.expect("IN has at least one value");
                self.bind(&negated(any, *not), want)?
            }
            Kind::Like(a, p, not) => {
                let a = self.bind(a, Some(Type::Text))?;
                let p = self.bind(p, Some(Type::Text))?;
                if a.ty() != Type::Text || p.ty() != Type::Text {
                    return Err(no_operator(a.ty(), "~~", p.ty(), at));
                }
                let like = TExpr::Binary(
                    Op::Like,
                    Box::new(a),
                    Box::new(p),
                    Type::Bool,
                );
                if *not {
                    TExpr::Unary(Op::Not, Box::new(like), Type::Bool)
                } else {
                    like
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
                let arith = !op.is_comparison();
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
            Kind::Json(j) => crate::json::bind(self, j, at)?,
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
        if let Some(func) = agg_fn(&f.name)
            && args.len() == 1
        {
            return self.aggregate(func, Some(&args[0]), at);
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

impl Binder<'_> {
    /// `a || b`: text after text (anything else is cast to text first,
    /// as PostgreSQL does), or bytes after bytes.
    fn concat(
        &mut self,
        a: &Expr,
        b: &Expr,
        at: Pos,
    ) -> Result<TExpr, SqlError> {
        let (na, nb) = (self.natural(a)?, self.natural(b)?);
        let bytes = matches!(
            (na, nb),
            (Some(Type::Bytes), Some(Type::Bytes) | None)
                | (None, Some(Type::Bytes))
        );
        let t = if bytes { Type::Bytes } else { Type::Text };
        let mut side = |e: &Expr, n: Option<Type>| -> Result<TExpr, SqlError> {
            let x = self.bind(e, Some(t))?;
            match (x.ty(), n) {
                (ty, _) if ty == t => Ok(x),
                (Type::Bytes, _) => {
                    Err(no_operator(na.unwrap_or(t), "||", nb.unwrap_or(t), at))
                }
                _ => fold(TExpr::Cast(Box::new(x), Type::Text), at),
            }
        };
        let a = side(a, na)?;
        let b = side(b, nb)?;
        Ok(TExpr::Binary(Op::Concat, Box::new(a), Box::new(b), t))
    }

    /// An aggregate call: bound once, kept in `aggs`, and referred to by
    /// its number (spec 13.4.1).
    fn aggregate(
        &mut self,
        f: AggFn,
        arg: Option<&Expr>,
        at: Pos,
    ) -> Result<TExpr, SqlError> {
        if let Err(clause) = self.aggs {
            return Err(err(
                "42803",
                format!("aggregate functions are not allowed in {clause}"),
                at,
            ));
        }
        if self.in_agg {
            return Err(err(
                "42803",
                "aggregate function calls cannot be nested".into(),
                at,
            ));
        }
        self.in_agg = true;
        let arg = match arg {
            Some(a) => {
                let want = match f {
                    AggFn::Sum | AggFn::Avg => None,
                    _ => Some(Type::Text),
                };
                let r = match self.natural(a)? {
                    Some(_) => self.bind(a, None),
                    None => self.bind(a, want.or(Some(Type::Text))),
                };
                Some(r.inspect_err(|_| self.in_agg = false)?)
            }
            None => None,
        };
        self.in_agg = false;
        let name = match f {
            AggFn::CountStar | AggFn::Count => "count",
            AggFn::Sum => "sum",
            AggFn::Avg => "avg",
            AggFn::Min => "min",
            AggFn::Max => "max",
        };
        let ty = match (f, arg.as_ref().map(TExpr::ty)) {
            (AggFn::CountStar | AggFn::Count, _) => Type::Int,
            (AggFn::Sum, Some(t @ (Type::Int | Type::Float))) => t,
            (AggFn::Avg, Some(Type::Int | Type::Float)) => Type::Float,
            (AggFn::Min | AggFn::Max, Some(t)) => t,
            (_, t) => {
                let t = t.map_or("unknown", Type::name);
                return Err(err(
                    "42883",
                    format!("function {name}({t}) does not exist"),
                    at,
                ));
            }
        };
        let list = self.aggs.as_mut().expect("checked above");
        let def = AggDef { f, arg, ty };
        let i = match list.iter().position(|d| *d == def) {
            Some(i) => i,
            None => {
                list.push(def);
                list.len() - 1
            }
        };
        Ok(TExpr::Agg(i, ty))
    }
}

fn negated(e: Expr, not: bool) -> Expr {
    if not {
        let pos = e.pos;
        Expr {
            kind: Kind::Unary(UnOp::Not, Box::new(e)),
            pos,
        }
    } else {
        e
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

/// A string literal read as a value of type `t`: PostgreSQL's input
/// functions in their simplest form. Since chapter 14 they live in the
/// VM (`platodb_vm::input`), because `cast` from text runs the same
/// rules on values a program reads; a literal is read with them once,
/// here, when the statement compiles.
pub fn literal(s: &str, t: Type, at: Pos) -> Result<Value, SqlError> {
    platodb_vm::input::parse(s, t).map_err(|(code, msg)| err(code, msg, at))
}

/// The name of a type for a `TypeName` the binder made itself.
pub fn type_name(t: Type) -> TypeName {
    TypeName {
        name: t.name().to_string(),
        pos: Pos(0),
    }
}
