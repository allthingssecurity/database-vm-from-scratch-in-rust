//! Chapter 24: random databases and random queries, and oracles that
//! check the answers without knowing them. A test oracle is whatever
//! tells a test that an answer is wrong; here it is the database itself,
//! asked the same question two ways that must agree:
//!
//! - TLP, ternary logic partitioning (Rigger and Su, OOPSLA 2020): a
//!   predicate p is true, false or NULL on every row, so the rows of a
//!   query are exactly those of the query with `WHERE p`, with `WHERE NOT
//!   p` and with `WHERE p IS NULL`, put together. For `min`, `max`,
//!   `count` and `sum` the three parts combine the same way.
//! - NoREC, non-optimizing reference engine construction (Rigger and Su,
//!   ESEC/FSE 2020): `count(*) ... WHERE p` may use an index and every
//!   other trick of the planner; `SELECT p ...` must compute p on every
//!   row, and the rows where it is true must be as many.
//! - LIMIT: the first n rows of a query sorted by all its columns are the
//!   rows of the same query with `LIMIT n` (a top-N sorter against a full
//!   sort).
//!
//! Everything comes from a seed, so a failure replays exactly, and the
//! same seed gives the same transcript on every build (spec 14.6).
//! `portable` keeps to SQL that SQLite and PostgreSQL answer the way
//! platodb does (no division by a column, no NaN, no casts, no float
//! or bool turned into text), for `examples/versus.rs`.

use std::fmt::Write as _;

/// SplitMix64, as in every chapter's tests.
#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.bits() % n
    }

    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Int,
    Float,
    Text,
    Bool,
}

impl Ty {
    fn sql(self) -> &'static str {
        match self {
            Ty::Int => "int",
            Ty::Float => "float",
            Ty::Text => "text",
            Ty::Bool => "bool",
        }
    }
}

/// A column a query can name: `t0.c1`, and its type.
#[derive(Debug, Clone)]
pub struct Col {
    pub name: String,
    pub ty: Ty,
}

/// An expression as a tree, so that a failing query can be made
/// smaller one node at a time (`shrinks`). Printed with parentheses
/// everywhere, so that precedence never differs between databases.
#[derive(Debug, Clone, PartialEq)]
pub enum E {
    Col(String, Ty),
    Lit(String, Ty),
    Neg(Box<E>),
    Not(Box<E>),
    Bin(&'static str, Box<E>, Box<E>, Ty),
    IsNull(Box<E>, bool),
    Distinct(Box<E>, Box<E>, bool),
    Between(Box<E>, Box<E>, Box<E>, bool),
    In(Box<E>, Vec<E>, bool),
    Like(Box<E>, String, bool),
    Len(Box<E>),
}

impl E {
    pub fn ty(&self) -> Ty {
        match self {
            E::Col(_, t) | E::Lit(_, t) | E::Bin(_, _, _, t) => *t,
            E::Neg(a) => a.ty(),
            E::Len(_) => Ty::Int,
            _ => Ty::Bool,
        }
    }

    pub fn sql(&self) -> String {
        let not = |n: bool| if n { "NOT " } else { "" };
        match self {
            E::Col(c, _) | E::Lit(c, _) => c.clone(),
            E::Neg(a) => format!("(-{})", a.sql()),
            E::Not(a) => format!("(NOT {})", a.sql()),
            E::Bin(op, a, b, _) => format!("({} {op} {})", a.sql(), b.sql()),
            E::IsNull(a, n) => format!("({} IS {}NULL)", a.sql(), not(*n)),
            E::Distinct(a, b, n) => {
                format!("({} IS {}DISTINCT FROM {})", a.sql(), not(*n), b.sql())
            }
            E::Between(a, lo, hi, n) => format!(
                "({} {}BETWEEN {} AND {})",
                a.sql(),
                not(*n),
                lo.sql(),
                hi.sql()
            ),
            E::In(a, xs, n) => {
                let xs: Vec<String> = xs.iter().map(E::sql).collect();
                format!("({} {}IN ({}))", a.sql(), not(*n), xs.join(", "))
            }
            E::Like(a, p, n) => format!("({} {}LIKE '{p}')", a.sql(), not(*n)),
            E::Len(a) => format!("length({})", a.sql()),
        }
    }

    /// Smaller expressions of the same type that might fail the same
    /// way: each child of that type, and for a literal, simpler ones.
    pub fn shrinks(&self) -> Vec<E> {
        let ty = self.ty();
        let mut out = Vec::new();
        let mut kids: Vec<&E> = Vec::new();
        match self {
            E::Col(..) => {}
            E::Lit(s, t) => {
                let simple = match t {
                    Ty::Int => "0",
                    Ty::Float => "0.0",
                    Ty::Text => "''",
                    Ty::Bool => "TRUE",
                };
                if s != simple {
                    out.push(E::Lit(simple.into(), *t));
                }
            }
            E::Neg(a) | E::Not(a) | E::IsNull(a, _) | E::Len(a) => kids.push(a),
            E::Like(a, _, _) => kids.push(a),
            E::Bin(_, a, b, _) | E::Distinct(a, b, _) => {
                kids.push(a);
                kids.push(b);
            }
            E::Between(a, b, c, _) => kids.extend([&**a, &**b, &**c]),
            E::In(a, xs, n) => {
                kids.push(a);
                kids.extend(xs.iter());
                for i in 0..xs.len() {
                    if xs.len() > 1 {
                        let mut ys = xs.clone();
                        ys.remove(i);
                        out.push(E::In(a.clone(), ys, *n));
                    }
                }
            }
        }
        for k in kids {
            if k.ty() == ty {
                out.push(k.clone());
            }
        }
        // Then each child shrunk in place.
        let rebuild = |i: usize, new: E| -> E {
            let mut e = self.clone();
            let mut n = 0;
            e.children_mut(&mut |c| {
                if n == i {
                    *c = new.clone();
                }
                n += 1;
            });
            e
        };
        let mut i = 0;
        let mut all = Vec::new();
        self.clone().children_mut(&mut |c| {
            all.push((i, c.shrinks()));
            i += 1;
        });
        for (i, smaller) in all {
            for s in smaller {
                out.push(rebuild(i, s));
            }
        }
        out
    }

    fn children_mut(&mut self, f: &mut dyn FnMut(&mut E)) {
        match self {
            E::Col(..) | E::Lit(..) => {}
            E::Neg(a) | E::Not(a) | E::IsNull(a, _) | E::Len(a) => f(a),
            E::Like(a, _, _) => f(a),
            E::Bin(_, a, b, _) | E::Distinct(a, b, _) => {
                f(a);
                f(b);
            }
            E::Between(a, b, c, _) => {
                f(a);
                f(b);
                f(c);
            }
            E::In(a, xs, _) => {
                f(a);
                xs.iter_mut().for_each(f);
            }
        }
    }
}

const TEXTS: &[&str] = &["a", "A", "b", "ab", "aB", "ba", "", "a_", "abc", " "];
const PATTERNS: &[&str] = &["a%", "%b", "_", "%", "A%", "a_", "%a%", "", "ab"];
const FLOATS: &[&str] = &["0.0", "0.5", "1.5", "(-2.25)", "3.0", "100.0"];

/// The generator: one seed, and whether to stay portable.
pub struct Gen {
    pub r: Rng,
    pub portable: bool,
}

/// A random database: its tables' columns, and the statements that make
/// it, one row per INSERT so that a failing case can lose rows one by
/// one.
#[derive(Debug, Clone)]
pub struct Schema {
    pub tables: Vec<(String, Vec<Col>)>,
    pub setup: Vec<String>,
}

/// A query in parts, so oracles can rebuild it with another WHERE.
#[derive(Debug, Clone)]
pub struct Query {
    pub items: Vec<E>,
    pub from: String,
    pub scope: Vec<Col>,
    pub base: Option<E>,
    /// The predicate the oracles partition by or count.
    pub p: E,
    /// For an aggregate query: the function, applied to the last item.
    pub agg: Option<&'static str>,
    /// With `agg`: GROUP BY the first item, a column.
    pub group: bool,
    pub limit: u64,
}

impl Query {
    fn filter(&self, extra: Option<String>) -> String {
        let base = self.base.as_ref().map(E::sql);
        match (base, extra) {
            (None, None) => String::new(),
            (Some(b), None) => format!(" WHERE {b}"),
            (None, Some(x)) => format!(" WHERE {x}"),
            (Some(b), Some(x)) => format!(" WHERE {b} AND {x}"),
        }
    }

    pub fn select(&self, extra: Option<String>) -> String {
        let items: Vec<String> = self.items.iter().map(E::sql).collect();
        let (items, group) = match (self.agg, self.group) {
            (Some(f), true) => (
                format!("{}, {f}({})", items[0], items[1]),
                format!(" GROUP BY {}", items[0]),
            ),
            (Some(f), false) => (format!("{f}({})", items[0]), String::new()),
            (None, _) => (items.join(", "), String::new()),
        };
        let w = self.filter(extra);
        format!("SELECT {items} FROM {}{w}{group}", self.from)
    }

    /// The three parts TLP compares with the whole.
    pub fn parts(&self) -> [String; 3] {
        let p = self.p.sql();
        [
            self.select(Some(p.clone())),
            self.select(Some(format!("(NOT {p})"))),
            self.select(Some(format!("({p} IS NULL)"))),
        ]
    }

    /// NoREC: the count the planner may optimize, and the predicate
    /// computed on every row.
    pub fn norec(&self) -> (String, String) {
        let p = self.p.sql();
        (
            format!(
                "SELECT count(*) FROM {}{}",
                self.from,
                self.filter(Some(p.clone()))
            ),
            format!("SELECT {p} FROM {}{}", self.from, self.filter(None)),
        )
    }

    /// Sorted by every column, with the order of NULLs spelled out (the
    /// three databases differ in their default).
    pub fn ordered(&self, limit: Option<u64>) -> String {
        let mut q = self.select(None);
        let keys: Vec<String> = (1..=self.items.len())
            .map(|i| {
                let d = if i % 2 == 0 {
                    " DESC NULLS FIRST"
                } else {
                    " NULLS LAST"
                };
                format!("{i}{d}")
            })
            .collect();
        write!(q, " ORDER BY {}", keys.join(", ")).unwrap();
        if let Some(n) = limit {
            write!(q, " LIMIT {n}").unwrap();
        }
        q
    }
}

impl Gen {
    pub fn new(seed: u64, portable: bool) -> Gen {
        Gen {
            r: Rng(seed),
            portable,
        }
    }

    fn lit(&mut self, ty: Ty) -> E {
        let r = &mut self.r;
        let s = match ty {
            Ty::Int => {
                let v = r.below(21) as i64 - 10;
                if v < 0 {
                    format!("({v})")
                } else {
                    v.to_string()
                }
            }
            Ty::Float => {
                if !self.portable && r.one_in(15) {
                    let s = r.pick(&["(-0.0)", "CAST('NaN' AS float)"]);
                    s.to_string()
                } else {
                    r.pick(FLOATS).to_string()
                }
            }
            Ty::Text => format!("'{}'", r.pick(TEXTS)),
            Ty::Bool => r.pick(&["TRUE", "FALSE"]).to_string(),
        };
        E::Lit(s, ty)
    }

    /// A value for a row: the literal of a type, NULL one time in six
    /// (never in a key column).
    fn value(&mut self, ty: Ty, key: bool) -> String {
        if !key && self.r.one_in(6) {
            return "NULL".into();
        }
        match self.lit(ty) {
            E::Lit(s, _) => s,
            _ => unreachable!(),
        }
    }

    pub fn schema(&mut self) -> Schema {
        let mut tables = Vec::new();
        let mut setup = Vec::new();
        let n = 1 + self.r.below(3);
        for t in 0..n {
            let name = format!("t{t}");
            let ncols = 2 + self.r.below(3);
            let mut cols = vec![Col {
                name: "id".into(),
                ty: Ty::Int,
            }];
            for c in 1..=ncols {
                let ty = *self.r.pick(&[
                    Ty::Int,
                    Ty::Int,
                    Ty::Float,
                    Ty::Text,
                    Ty::Bool,
                ]);
                cols.push(Col {
                    name: format!("c{c}"),
                    ty,
                });
            }
            // A primary key on id, on (c1, id), or none (a rowid table,
            // chapter 22).
            let kind = self.r.below(4);
            let defs: Vec<String> = cols
                .iter()
                .map(|c| format!("{} {}", c.name, c.ty.sql()))
                .collect();
            let key = match kind {
                0 => ", PRIMARY KEY (c1, id)",
                1 => "",
                _ => ", PRIMARY KEY (id)",
            };
            // Chapter 19's column copy, now and then (platodb only).
            let with = if !self.portable && self.r.one_in(4) {
                " WITH (layout = columnar)"
            } else {
                ""
            };
            setup.push(format!(
                "CREATE TABLE {name} ({}{key}){with}",
                defs.join(", ")
            ));
            let rows = if self.r.one_in(5) {
                25 + self.r.below(300)
            } else {
                self.r.below(25)
            };
            for id in 1..=rows {
                let mut vals = vec![id.to_string()];
                for (i, c) in cols.iter().enumerate().skip(1) {
                    vals.push(self.value(c.ty, kind == 0 && i == 1));
                }
                setup.push(format!(
                    "INSERT INTO {name} VALUES ({})",
                    vals.join(", ")
                ));
            }
            for i in 0..self.r.below(3) {
                let a = 1 + self.r.below(ncols);
                let b = 1 + self.r.below(ncols);
                let on = if a == b || self.r.one_in(2) {
                    format!("c{a}")
                } else {
                    format!("c{a}, c{b}")
                };
                setup
                    .push(format!("CREATE INDEX {name}_i{i} ON {name} ({on})"));
            }
            let scope: Vec<Col> = cols
                .iter()
                .skip(1)
                .filter(|c| !(kind == 0 && c.name == "c1"))
                .cloned()
                .collect();
            // Now and then rows change after they were written, so that
            // indexes are kept up to date, not only filled.
            for _ in 0..self.r.below(3) {
                if scope.is_empty() {
                    break;
                }
                let all = cols.clone();
                let p = self.pred(&all, 2);
                if self.r.one_in(3) {
                    setup.push(format!("DELETE FROM {name} WHERE {}", p.sql()));
                } else {
                    let c = self.r.pick(&scope).clone();
                    let e = self.expr(&all, c.ty, 1);
                    setup.push(format!(
                        "UPDATE {name} SET {} = {} WHERE {}",
                        c.name,
                        e.sql(),
                        p.sql()
                    ));
                }
            }
            tables.push((name, cols));
        }
        // Statistics change plans (chapter 15), never answers.
        if !self.portable && self.r.one_in(3) {
            setup.push("ANALYZE".into());
        }
        Schema { tables, setup }
    }

    fn col(&mut self, scope: &[Col], ty: Ty) -> Option<E> {
        let of: Vec<&Col> = scope.iter().filter(|c| c.ty == ty).collect();
        if of.is_empty() {
            return None;
        }
        let c = self.r.pick(&of);
        Some(E::Col(c.name.clone(), ty))
    }

    fn leaf(&mut self, scope: &[Col], ty: Ty) -> E {
        if self.r.below(3) > 0
            && let Some(c) = self.col(scope, ty)
        {
            return c;
        }
        self.lit(ty)
    }

    /// An expression of type `ty`.
    pub fn expr(&mut self, scope: &[Col], ty: Ty, depth: u32) -> E {
        if depth == 0 || self.r.one_in(3) {
            return self.leaf(scope, ty);
        }
        let d = depth - 1;
        match ty {
            Ty::Bool => self.pred(scope, depth),
            Ty::Int => match self.r.below(6) {
                0 => E::Neg(Box::new(self.expr(scope, Ty::Int, d))),
                1 => E::Len(Box::new(self.expr(scope, Ty::Text, d))),
                2 | 3 => {
                    let op = *self.r.pick(&["+", "-", "*"]);
                    let a = self.expr(scope, Ty::Int, d);
                    let b = self.expr(scope, Ty::Int, d);
                    E::Bin(op, Box::new(a), Box::new(b), Ty::Int)
                }
                _ => {
                    let op = *self.r.pick(&["/", "%"]);
                    let a = self.expr(scope, Ty::Int, d);
                    // Divisors are constants that are not 0, except in
                    // platodb's own runs, where 22012 is a fine answer.
                    let b = if !self.portable && self.r.one_in(4) {
                        self.expr(scope, Ty::Int, d)
                    } else {
                        let v = 1 + self.r.below(5) as i64;
                        let v = if self.r.one_in(2) { -v } else { v };
                        let s = if v < 0 {
                            format!("({v})")
                        } else {
                            v.to_string()
                        };
                        E::Lit(s, Ty::Int)
                    };
                    E::Bin(op, Box::new(a), Box::new(b), Ty::Int)
                }
            },
            Ty::Float => match self.r.below(3) {
                0 => E::Neg(Box::new(self.expr(scope, Ty::Float, d))),
                _ => {
                    let op = *self.r.pick(&["+", "-", "*"]);
                    let a = self.expr(scope, Ty::Float, d);
                    // An int on one side: the other is promoted.
                    let bt = if self.r.one_in(3) { Ty::Int } else { Ty::Float };
                    let b = self.expr(scope, bt, d);
                    E::Bin(op, Box::new(a), Box::new(b), Ty::Float)
                }
            },
            Ty::Text => {
                let a = self.expr(scope, Ty::Text, d);
                let bt = if self.r.one_in(4) { Ty::Int } else { Ty::Text };
                let b = self.expr(scope, bt, d);
                E::Bin("||", Box::new(a), Box::new(b), Ty::Text)
            }
        }
    }

    fn any_ty(&mut self) -> Ty {
        *self
            .r
            .pick(&[Ty::Int, Ty::Int, Ty::Float, Ty::Text, Ty::Bool])
    }

    /// A comparable pair of types: equal, or int with float.
    fn pair(&mut self) -> (Ty, Ty) {
        let t = self.any_ty();
        if t == Ty::Int && self.r.one_in(4) {
            (Ty::Int, Ty::Float)
        } else {
            (t, t)
        }
    }

    /// A predicate: a bool expression, NULL on some rows.
    pub fn pred(&mut self, scope: &[Col], depth: u32) -> E {
        if depth == 0 {
            return self.leaf(scope, Ty::Bool);
        }
        let d = depth - 1;
        let n = self.r.one_in(3);
        match self.r.below(10) {
            0..=2 => {
                let (ta, tb) = self.pair();
                let op = *self.r.pick(&["=", "<>", "<", "<=", ">", ">="]);
                let a = self.expr(scope, ta, d);
                let b = if self.r.one_in(12) {
                    E::Lit("NULL".into(), tb)
                } else {
                    self.expr(scope, tb, d)
                };
                E::Bin(op, Box::new(a), Box::new(b), Ty::Bool)
            }
            3 => {
                let op = *self.r.pick(&["AND", "OR"]);
                let a = self.pred(scope, d);
                let b = self.pred(scope, d);
                E::Bin(op, Box::new(a), Box::new(b), Ty::Bool)
            }
            4 => E::Not(Box::new(self.pred(scope, d))),
            5 => {
                let t = self.any_ty();
                E::IsNull(Box::new(self.expr(scope, t, d)), n)
            }
            6 => {
                let (ta, tb) = self.pair();
                let a = self.expr(scope, ta, d);
                let b = self.expr(scope, tb, d);
                E::Distinct(Box::new(a), Box::new(b), n)
            }
            7 => {
                let (ta, tb) = self.pair();
                let a = self.expr(scope, ta, d);
                let lo = self.expr(scope, tb, d);
                let hi = self.expr(scope, tb, d);
                E::Between(Box::new(a), Box::new(lo), Box::new(hi), n)
            }
            8 => {
                let (ta, tb) = self.pair();
                let a = self.expr(scope, ta, d);
                let k = 1 + self.r.below(4);
                let xs = (0..k)
                    .map(|_| {
                        if self.r.one_in(8) {
                            E::Lit("NULL".into(), tb)
                        } else {
                            self.expr(scope, tb, 0)
                        }
                    })
                    .collect();
                E::In(Box::new(a), xs, n)
            }
            _ => {
                let a = self.expr(scope, Ty::Text, d);
                let p = self.r.pick(PATTERNS).to_string();
                E::Like(Box::new(a), p, n)
            }
        }
    }

    /// A query on one table or on two joined, with what its oracles
    /// need.
    pub fn query(&mut self, s: &Schema) -> Query {
        let (a, acols) = self.r.pick(&s.tables).clone();
        let mut scope: Vec<Col> = Vec::new();
        let qual = |t: &str, cs: &[Col]| -> Vec<Col> {
            cs.iter()
                .map(|c| Col {
                    name: format!("{t}.{}", c.name),
                    ty: c.ty,
                })
                .collect()
        };
        scope.extend(qual(&a, &acols));
        let mut from = a.clone();
        if s.tables.len() > 1 && self.r.one_in(3) {
            let (b, bcols) = self.r.pick(&s.tables).clone();
            let alias = if b == a { format!("{b}x") } else { b.clone() };
            let bscope = qual(&alias, &bcols);
            let shown = if b == a { format!("{b} AS {alias}") } else { b };
            // Join on two columns of one type when there are some.
            let pairs: Vec<(Col, Col)> = scope
                .iter()
                .flat_map(|x| {
                    bscope
                        .iter()
                        .filter(|y| y.ty == x.ty && x.ty != Ty::Bool)
                        .map(|y| (x.clone(), y.clone()))
                })
                .collect();
            if pairs.is_empty() || self.r.one_in(4) {
                from = format!("{from}, {shown}");
            } else {
                let (x, y) = self.r.pick(&pairs).clone();
                from =
                    format!("{from} JOIN {shown} ON {} = {}", x.name, y.name);
            }
            scope.extend(bscope);
        }
        let agg = if self.r.one_in(3) {
            Some(*self.r.pick(&["min", "max", "count", "sum"]))
        } else {
            None
        };
        let group = agg.is_some() && self.r.one_in(2);
        let n = if agg.is_some() {
            1
        } else {
            1 + self.r.below(3)
        };
        let mut items = Vec::new();
        if group {
            // A column (GROUP BY 2 would name the second item).
            let c = self.r.pick(&scope).clone();
            items.push(E::Col(c.name, c.ty));
        }
        for _ in 0..n {
            let t = match agg {
                Some("sum") => *self.r.pick(&[Ty::Int, Ty::Float]),
                Some(_) => *self.r.pick(&[Ty::Int, Ty::Float, Ty::Text]),
                None => self.any_ty(),
            };
            let e = if self.r.one_in(2) {
                self.leaf(&scope, t)
            } else {
                self.expr(&scope, t, 2)
            };
            items.push(e);
        }
        let base = if self.r.one_in(3) {
            Some(self.pred(&scope, 2))
        } else {
            None
        };
        let p = self.pred(&scope, 3);
        Query {
            items,
            from,
            scope,
            base,
            p,
            agg,
            group,
            limit: self.r.below(6),
        }
    }
}

// ---- The oracles ---------------------------------------------------------

use platodb_format::Value;

/// What runs a statement: platodb here, SQLite or PostgreSQL in
/// `examples/versus.rs`. Rows, or the SQLSTATE of the error.
pub type Rows = Result<Vec<Vec<Value>>, String>;

/// What an oracle says about one query.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// The two ways agree; a digest of what they gave, for transcripts.
    Same(String),
    /// A statement failed (SQLSTATE): no verdict, counted apart.
    Error(String),
    /// The two ways disagree: a bug, here or in the oracle.
    Differ(String),
}

/// A row as text, every bit of every value kept.
pub fn row_text(r: &[Value]) -> String {
    let v: Vec<String> = r.iter().map(|v| format!("{v:?}")).collect();
    format!("({})", v.join(", "))
}

fn sorted(rows: &[Vec<Value>]) -> Vec<String> {
    let mut v: Vec<String> = rows.iter().map(|r| row_text(r)).collect();
    v.sort();
    v
}

fn digest(lines: &[String]) -> String {
    let mut all = Vec::new();
    for l in lines {
        all.extend_from_slice(l.as_bytes());
        all.push(b'\n');
    }
    format!(
        "{} rows {:08x}",
        lines.len(),
        platodb_format::crc32c::checksum(&all)
    )
}

/// Combines the parts' aggregates the way the whole computes it.
fn combine(f: &str, parts: &[Value]) -> Value {
    let present: Vec<&Value> =
        parts.iter().filter(|v| **v != Value::Null).collect();
    match f {
        "count" => Value::Int(
            parts
                .iter()
                .map(|v| if let Value::Int(n) = v { *n } else { 0 })
                .sum(),
        ),
        "min" => present.iter().min().map_or(Value::Null, |v| (*v).clone()),
        "max" => present.iter().max().map_or(Value::Null, |v| (*v).clone()),
        _ => {
            let mut acc: Option<Value> = None;
            for v in present {
                acc = Some(match (acc, v) {
                    (None, v) => v.clone(),
                    (Some(Value::Int(a)), Value::Int(b)) => {
                        Value::Int(a.wrapping_add(*b))
                    }
                    (Some(Value::Float(a)), Value::Float(b)) => {
                        Value::Float(a + b)
                    }
                    (Some(a), _) => a,
                });
            }
            acc.unwrap_or(Value::Null)
        }
    }
}

/// An aggregate's value for comparison: 0.0 and -0.0 are the same
/// number, and `min` may keep either.
fn agg_text(v: &Value) -> String {
    match v {
        Value::Float(f) if *f == 0.0 => "Float(0.0)".into(),
        v => format!("{v:?}"),
    }
}

/// TLP: the whole against its three parts.
pub fn tlp(q: &Query, run: &mut dyn FnMut(&str) -> Rows) -> Verdict {
    let whole = match run(&q.select(None)) {
        Ok(r) => r,
        Err(c) => return Verdict::Error(c),
    };
    let mut parts = Vec::new();
    for s in q.parts() {
        match run(&s) {
            Ok(r) => parts.push(r),
            Err(c) => return Verdict::Error(c),
        }
    }
    if let (Some(f), true) = (q.agg, q.group) {
        // Per group: the parts' values for that group, combined. Groups
        // are told apart as SQL does (0.0 and -0.0 are one group, whose
        // value is its first row's), so they are keyed by value.
        let mut want: BTreeMap<Value, Vec<Value>> = BTreeMap::new();
        for p in &parts {
            for r in p {
                want.entry(r[0].clone()).or_default().push(r[1].clone());
            }
        }
        let got: BTreeMap<String, String> = whole
            .iter()
            .map(|r| (agg_text(&r[0]), agg_text(&r[1])))
            .collect();
        let want: BTreeMap<String, String> = want
            .into_iter()
            .map(|(g, vs)| (agg_text(&g), agg_text(&combine(f, &vs))))
            .collect();
        return if got == want {
            let lines: Vec<String> =
                got.iter().map(|(g, v)| format!("{g} {v}")).collect();
            Verdict::Same(digest(&lines))
        } else {
            let d = got.iter().find(|(g, v)| want.get(*g) != Some(v));
            Verdict::Differ(format!(
                "{} groups whole, {} from the parts; first difference: {d:?} against {:?}",
                got.len(),
                want.len(),
                d.and_then(|(g, _)| want.get(g))
            ))
        };
    }
    if let Some(f) = q.agg {
        let one =
            |r: &Vec<Vec<Value>>| r.first().and_then(|r| r.first()).cloned();
        let w = one(&whole).unwrap_or(Value::Null);
        let ps: Vec<Value> = parts
            .iter()
            .map(|p| one(p).unwrap_or(Value::Null))
            .collect();
        let c = combine(f, &ps);
        return if agg_text(&w) == agg_text(&c) {
            Verdict::Same(format!("{f} {}", agg_text(&w)))
        } else {
            Verdict::Differ(format!(
                "whole: {w:?}; parts: {ps:?}, which combine to {c:?}"
            ))
        };
    }
    let w = sorted(&whole);
    let mut p: Vec<String> = parts.iter().flat_map(|r| sorted(r)).collect();
    p.sort();
    if w == p {
        Verdict::Same(digest(&w))
    } else {
        Verdict::Differ(format!(
            "whole: {} rows; parts: {} + {} + {} rows",
            whole.len(),
            parts[0].len(),
            parts[1].len(),
            parts[2].len()
        ))
    }
}

/// NoREC: rows counted with the predicate in WHERE against rows where
/// the predicate, computed in the select list, is true.
pub fn norec(q: &Query, run: &mut dyn FnMut(&str) -> Rows) -> Verdict {
    let (fast, slow) = q.norec();
    let n = match run(&fast) {
        Ok(r) => match r.first().and_then(|r| r.first()) {
            Some(Value::Int(n)) => *n,
            other => return Verdict::Differ(format!("count gave {other:?}")),
        },
        Err(c) => return Verdict::Error(c),
    };
    let rows = match run(&slow) {
        Ok(r) => r,
        Err(c) => return Verdict::Error(c),
    };
    let t = rows
        .iter()
        .filter(|r| matches!(r.first(), Some(Value::Bool(true))))
        .count() as i64;
    if n == t {
        Verdict::Same(format!("{n} of {}", rows.len()))
    } else {
        Verdict::Differ(format!(
            "count(*) with WHERE: {n}; true in the select list: {t} of {}",
            rows.len()
        ))
    }
}

/// LIMIT: a top-N sort against the first rows of the full sort.
pub fn limit(q: &Query, run: &mut dyn FnMut(&str) -> Rows) -> Verdict {
    let all = match run(&q.ordered(None)) {
        Ok(r) => r,
        Err(c) => return Verdict::Error(c),
    };
    let top = match run(&q.ordered(Some(q.limit))) {
        Ok(r) => r,
        Err(c) => return Verdict::Error(c),
    };
    let want: Vec<String> = all
        .iter()
        .take(q.limit as usize)
        .map(|r| row_text(r))
        .collect();
    let got: Vec<String> = top.iter().map(|r| row_text(r)).collect();
    if want == got {
        Verdict::Same(digest(&got))
    } else {
        Verdict::Differ(format!(
            "LIMIT {}: {} rows, first {:?}; full sort's first: {:?}",
            q.limit,
            got.len(),
            got.first(),
            want.first()
        ))
    }
}

/// The oracles by name, for the tally and for `reduce`.
pub const ORACLES: [&str; 3] = ["tlp", "norec", "limit"];

pub fn oracle(
    name: &str,
    q: &Query,
    run: &mut dyn FnMut(&str) -> Rows,
) -> Option<Verdict> {
    match name {
        "tlp" => Some(tlp(q, run)),
        "norec" => Some(norec(q, run)),
        "limit" if q.agg.is_none() => Some(limit(q, run)),
        _ => None,
    }
}

/// Minimisation: a failing case made as small as it will go while it
/// still fails the same oracle. First the setup loses statements one at
/// a time (rows, indexes, updates), then the predicate, the select list
/// and the base filter lose nodes. `fails` opens a new database with
/// the given setup and runs the oracle.
pub fn reduce(
    setup: &[String],
    q: &Query,
    fails: &mut dyn FnMut(&[String], &Query) -> bool,
) -> (Vec<String>, Query) {
    let mut s = setup.to_vec();
    let mut q = q.clone();
    loop {
        let mut smaller = false;
        let mut i = 0;
        while i < s.len() {
            // CREATE TABLE stays: every query names its tables.
            if s[i].starts_with("CREATE TABLE") {
                i += 1;
                continue;
            }
            let mut t = s.clone();
            t.remove(i);
            if fails(&t, &q) {
                s = t;
                smaller = true;
            } else {
                i += 1;
            }
        }
        if q.base.is_some() {
            let mut t = q.clone();
            t.base = None;
            if fails(&s, &t) {
                q = t;
                smaller = true;
            }
        }
        'p: for cand in q.p.shrinks() {
            let mut t = q.clone();
            t.p = cand;
            if fails(&s, &t) {
                q = t;
                smaller = true;
                break 'p;
            }
        }
        for k in 0..q.items.len() {
            if q.items.len() > 1 && q.agg.is_none() && !q.group {
                let mut t = q.clone();
                t.items.remove(k);
                if fails(&s, &t) {
                    q = t;
                    smaller = true;
                    break;
                }
            }
            for cand in q.items[k].shrinks() {
                let mut t = q.clone();
                t.items[k] = cand;
                if fails(&s, &t) {
                    q = t;
                    smaller = true;
                    break;
                }
            }
        }
        if !smaller {
            return (s, q);
        }
    }
}

// ---- platodb's own runs ----------------------------------------------------

use platodb::{Database, Fixed, Options, Source};
use platodb_store::MemVfs;
use std::collections::BTreeMap;
use std::path::Path;

/// The suite's host (spec 14.2), with fuel for any query here and the
/// suite's sort memory of 4,096 bytes, so sorts and hash joins spill.
fn host() -> crate::SuiteHost {
    crate::SuiteHost(Fixed {
        fuel: 1 << 32,
        ..crate::HOST
    })
}

/// A new database in memory with the setup run; a failed statement is
/// part of the case (its SQLSTATE goes to the transcript).
pub fn open(setup: &[String]) -> (Database, Vec<String>) {
    let vfs = MemVfs::new();
    let db = Database::open_with(
        &vfs,
        Path::new("random.db"),
        Options::default(),
        Box::new(host()),
    )
    .expect("a new database in memory");
    let mut errors = Vec::new();
    for s in setup {
        if let Err(c) = exec(&db, s) {
            errors.push(format!("{c} {s}"));
        }
    }
    (db, errors)
}

/// The rows of a statement, or its SQLSTATE. A panic is a bug in
/// platodb, reported as the code `panic` with its message.
pub fn exec(db: &Database, sql: &str) -> Rows {
    let code = |e: platodb::Error| e.code().unwrap_or("XX000").to_string();
    let go = || -> Rows {
        let mut st = db.prepare(Source::sql(sql)).map_err(code)?;
        let mut rows = Vec::new();
        while st.step().map_err(code)? {
            rows.push(st.row().to_vec());
        }
        Ok(rows)
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(go)) {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("panic: {msg}"))
        }
    }
}

/// What a campaign found.
#[derive(Default)]
pub struct Tally {
    pub databases: u64,
    pub queries: u64,
    pub setup_errors: BTreeMap<String, u64>,
    /// Per oracle: agreed, errors by SQLSTATE, disagreements.
    pub same: BTreeMap<&'static str, u64>,
    pub errors: BTreeMap<(&'static str, String), u64>,
    pub differ: Vec<String>,
}

/// `n` random queries from `seed`, on databases of 50 queries each, all
/// three oracles on each; the transcript gets one line per oracle run.
pub fn campaign(n: u64, seed: u64, transcript: &mut String) -> Tally {
    let mut t = Tally::default();
    let mut g = Gen::new(seed, false);
    let mut done = 0;
    while done < n {
        let s = g.schema();
        t.databases += 1;
        let (db, errors) = open(&s.setup);
        for e in &errors {
            let code = e.split(' ').next().unwrap_or("").to_string();
            *t.setup_errors.entry(code).or_default() += 1;
            writeln!(transcript, "db {} setup {e}", t.databases).unwrap();
        }
        for _ in 0..50.min(n - done) {
            let q = g.query(&s);
            done += 1;
            t.queries += 1;
            for name in ORACLES {
                let mut run = |sql: &str| exec(&db, sql);
                let Some(v) = oracle(name, &q, &mut run) else {
                    continue;
                };
                writeln!(transcript, "q {done} {name} {v:?}").unwrap();
                match v {
                    Verdict::Same(_) => *t.same.entry(name).or_default() += 1,
                    Verdict::Error(c) => {
                        let c = if c.starts_with("panic") {
                            t.differ.push(failure(&s.setup, &q, name, &c));
                            "panic".into()
                        } else {
                            c
                        };
                        *t.errors.entry((name, c)).or_default() += 1
                    }
                    Verdict::Differ(d) => {
                        t.differ.push(failure(&s.setup, &q, name, &d))
                    }
                }
            }
        }
    }
    t
}

/// A disagreement, made minimal, as a script anyone can run.
fn failure(setup: &[String], q: &Query, name: &str, what: &str) -> String {
    let same_kind = |v: &Verdict| match v {
        Verdict::Differ(_) => true,
        Verdict::Error(c) => c.starts_with("panic"),
        Verdict::Same(_) => false,
    };
    let mut fails = |s: &[String], q: &Query| {
        let (db, _) = open(s);
        let mut run = |sql: &str| exec(&db, sql);
        oracle(name, q, &mut run).is_some_and(|v| same_kind(&v))
    };
    let (s, q) = reduce(setup, q, &mut fails);
    let (db, _) = open(&s);
    let mut out = format!("{name}: {what}\n-- reduced to:\n");
    for l in &s {
        writeln!(out, "{l};").unwrap();
    }
    let qs: Vec<String> = match name {
        "tlp" => {
            let mut v = vec![q.select(None)];
            v.extend(q.parts());
            v
        }
        "norec" => {
            let (a, b) = q.norec();
            vec![a, b]
        }
        _ => vec![q.ordered(None), q.ordered(Some(q.limit))],
    };
    for sql in qs {
        writeln!(out, "{sql};").unwrap();
        match exec(&db, &sql) {
            Ok(rows) => {
                for r in rows.iter().take(8) {
                    writeln!(out, "--   {}", row_text(r)).unwrap();
                }
                writeln!(out, "--   {} rows", rows.len()).unwrap();
            }
            Err(c) => writeln!(out, "--   error {c}").unwrap(),
        }
    }
    let mut run = |sql: &str| exec(&db, sql);
    writeln!(out, "-- now: {:?}", oracle(name, &q, &mut run)).unwrap();
    out
}
