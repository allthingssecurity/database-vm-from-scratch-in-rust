//! The abstract syntax tree (AST): a statement as the parser understood
//! it, with the punctuation gone. `1 + 2 * 3` becomes an addition whose
//! right side is a multiplication; the parentheses a person may write
//! around `2 * 3` leave no trace, because the tree's shape already says
//! which operation happens first.
//!
//! Printing a tree (the `Display` impls) gives SQL text again, with only
//! the parentheses the parser needs to rebuild the same tree. Two uses:
//! the catalog keeps each table's `CREATE TABLE` in this form, and the
//! round-trip test (`tests/roundtrip.rs`) prints random trees and parses
//! them back.

use std::fmt;

/// Where a node starts in the SQL text, in bytes. Every `Pos` equals
/// every other, so two trees compare equal when they have the same
/// shape, wherever their text was.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pos(pub usize);

impl PartialEq for Pos {
    fn eq(&self, _: &Pos) -> bool {
        true
    }
}

/// A name: folded to lower case unless it was "quoted".
#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub pos: Pos,
}

// A SELECT is the biggest statement by far; one statement is parsed at
// a time, so its size costs nothing worth a box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    CreateTable(CreateTable),
    Insert(Insert),
    Select(Select),
    Explain(Box<Stmt>),
    /// Chapter 14.
    CreateIndex(CreateIndex),
    Update(Update),
    Delete(Delete),
    /// `DROP TABLE name` (false) or `DROP INDEX name` (true).
    Drop(Ident, bool),
    /// Chapter 15. `ANALYZE [table]`.
    Analyze(Option<Ident>),
    /// `EXPLAIN QUERY PLAN s` (false) or `EXPLAIN ANALYZE s` (true):
    /// the plan the planner chose, with its estimates, and for ANALYZE
    /// the counts of a run beside them.
    ExplainPlan(Box<Stmt>, bool),
}

/// `CREATE [UNIQUE] INDEX name ON table (col [ASC|DESC], ...)`
#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndex {
    pub name: Ident,
    pub table: Ident,
    pub unique: bool,
    /// Each column, and true if it is descending.
    pub columns: Vec<(Ident, bool)>,
}

/// `UPDATE t SET col = e, ... [WHERE e]`
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub table: Ident,
    pub set: Vec<(Ident, Expr)>,
    pub filter: Option<Expr>,
}

/// `DELETE FROM t [WHERE e]`
#[derive(Debug, Clone, PartialEq)]
pub struct Delete {
    pub table: Ident,
    pub filter: Option<Expr>,
}

/// One term of ORDER BY: an expression (an output column's number or
/// name, or any expression), its direction, and where NULLs go: None
/// for the default, PostgreSQL's (last when ascending).
#[derive(Debug, Clone, PartialEq)]
pub struct OrderTerm {
    pub expr: Expr,
    pub desc: bool,
    pub nulls_first: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTable {
    pub name: Ident,
    pub columns: Vec<ColumnDef>,
    /// `PRIMARY KEY (a, b)` after the columns, if written.
    pub key: Option<Vec<Ident>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDef {
    pub name: Ident,
    /// The type as written, lower case: `int`, `double precision`.
    pub ty: TypeName,
    /// `PRIMARY KEY` written after this column's type.
    pub primary_key: bool,
    /// `NOT NULL` (chapter 14).
    pub not_null: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeName {
    pub name: String,
    pub pos: Pos,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Insert {
    pub table: Ident,
    /// The columns named after the table; empty means all, in order.
    pub columns: Vec<Ident>,
    pub rows: Vec<Vec<Expr>>,
    /// `INSERT ... SELECT` (chapter 14): the query, in place of rows.
    pub query: Option<Box<Select>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Select {
    pub items: Vec<Item>,
    /// Chapter 15: the tables of FROM, in the order written; empty for
    /// none.
    pub from: Vec<FromItem>,
    pub filter: Option<Expr>,
    /// Chapter 14: GROUP BY, HAVING, ORDER BY, LIMIT and OFFSET.
    pub group: Vec<Expr>,
    pub having: Option<Expr>,
    pub order: Vec<OrderTerm>,
    pub limit: Option<Expr>,
    pub offset: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// `*`: every column of the table, in order.
    Star(Pos),
    Expr {
        expr: Expr,
        alias: Option<Ident>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRef {
    pub name: Ident,
    pub alias: Option<Ident>,
}

/// One table of FROM (chapter 15) and how it was joined to the tables
/// before it. platodb has inner joins only: `JOIN ... ON e` keeps the
/// pairs where `e` is true, which is what `, t ... WHERE e` keeps, so
/// the binder adds every ON condition to WHERE.
#[derive(Debug, Clone, PartialEq)]
pub struct FromItem {
    pub table: TableRef,
    pub join: Join,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Join {
    /// The first table.
    First,
    /// `, t`
    Comma,
    /// `CROSS JOIN t`
    Cross,
    /// `[INNER] JOIN t ON e`
    On(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: Kind,
    pub pos: Pos,
}

/// A float literal that compares by its bits: `-0.0` and `0.0` are two
/// literals, as they are two constants (spec 7.3).
#[derive(Debug, Clone, Copy)]
pub struct F64(pub f64);

impl PartialEq for F64 {
    fn eq(&self, o: &F64) -> bool {
        self.0.to_bits() == o.0.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    /// `||` (chapter 14).
    Concat,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Null,
    Bool(bool),
    Int(i64),
    Float(F64),
    Str(String),
    Bytes(Vec<u8>),
    /// `TIMESTAMP '2026-01-05 10:00:00'`: a type name and a string.
    Typed(TypeName, String),
    /// `$1` is 1; a `?` gets the next number.
    Param(u32),
    Column(Option<Ident>, Ident),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `e IS NULL`, or with `true`, `e IS NOT NULL`.
    IsNull(Box<Expr>, bool),
    /// `a IS DISTINCT FROM b`, or with `true`, `IS NOT DISTINCT FROM`.
    IsDistinct(Box<Expr>, Box<Expr>, bool),
    /// `CAST(e AS t)`, or `e::t` when the flag is true.
    Cast(Box<Expr>, TypeName, bool),
    Call(Ident, Vec<Expr>),
    /// Chapter 14. `count(*)`.
    CountStar,
    /// `e [NOT] BETWEEN a AND b`, with `true` for NOT.
    Between(Box<Expr>, Box<Expr>, Box<Expr>, bool),
    /// `e [NOT] IN (a, b, ...)`.
    In(Box<Expr>, Vec<Expr>, bool),
    /// `e [NOT] LIKE p`.
    Like(Box<Expr>, Box<Expr>, bool),
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Or => "OR",
            BinOp::And => "AND",
            BinOp::Eq => "=",
            BinOp::Ne => "<>",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Concat => "||",
        }
    }

    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
        )
    }
}

/// Binding powers, after PostgreSQL's precedence table (lowest first):
/// OR, AND, NOT, IS, comparisons, + -, * / %, unary minus, `::`. An
/// infix operator has a left and a right power; the parser keeps going
/// while the next operator's left power is at least the current minimum.
/// Left associative means the right power is one more than the left.
pub mod bp {
    pub const OR: (u8, u8) = (1, 2);
    pub const AND: (u8, u8) = (3, 4);
    pub const NOT: u8 = 5;
    pub const IS: (u8, u8) = (7, 8);
    pub const CMP: (u8, u8) = (9, 10);
    /// BETWEEN, IN, LIKE: PostgreSQL puts them between IS and the
    /// comparisons; here they bind as a comparison does.
    pub const RANGE: (u8, u8) = (9, 10);
    /// `||`, PostgreSQL's "any other operator", above comparison.
    pub const CONCAT: (u8, u8) = (10, 11);
    pub const ADD: (u8, u8) = (11, 12);
    pub const MUL: (u8, u8) = (13, 14);
    pub const NEG: u8 = 15;
    pub const CAST: u8 = 17;
    /// A literal, a name, a call: nothing can split it.
    pub const ATOM: u8 = 100;
}

pub fn binding(op: BinOp) -> (u8, u8) {
    match op {
        BinOp::Or => bp::OR,
        BinOp::And => bp::AND,
        BinOp::Add | BinOp::Sub => bp::ADD,
        BinOp::Mul | BinOp::Div | BinOp::Rem => bp::MUL,
        BinOp::Concat => bp::CONCAT,
        _ => bp::CMP,
    }
}

/// SQL's reserved words that a name must not be without quotes.
pub const RESERVED: [&str; 40] = [
    "and", "as", "cast", "create", "distinct", "explain", "false", "from",
    "insert", "into", "is", "not", "null", "or", "primary", "select", "table",
    "true", "values", "where",
    // Chapter 14: words that may follow an item or a table name, and so
    // must not be taken for an alias.
    "asc", "between", "desc", "group", "having", "in", "like", "limit",
    "offset", "on", "order", "unique",
    // Chapter 15: the words of joins, so that none is taken for an
    // alias (`FROM users LEFT JOIN ...` is then refused at LEFT).
    "join", "inner", "cross", "left", "right", "full", "natural", "using",
];

impl fmt::Display for Ident {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut b = self.name.bytes();
        let plain = b
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == b'_')
            && b.all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'
            })
            && !RESERVED.contains(&self.name.as_str());
        if plain {
            write!(f, "{}", self.name)
        } else {
            write!(f, "\"{}\"", self.name.replace('"', "\"\""))
        }
    }
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

impl Expr {
    /// How tightly the printed expression holds together: a parent
    /// puts it in parentheses when it needs more than this.
    fn power(&self) -> u8 {
        match &self.kind {
            Kind::Binary(op, ..) => binding(*op).0,
            Kind::Unary(UnOp::Not, _) => bp::NOT,
            Kind::Unary(..) => bp::NEG,
            Kind::IsNull(..) | Kind::IsDistinct(..) => bp::IS.0,
            Kind::Between(..) | Kind::In(..) | Kind::Like(..) => bp::RANGE.0,
            Kind::Cast(_, _, true) => bp::CAST,
            // A negative number prints with its minus, like a unary minus.
            Kind::Int(i) if *i < 0 => bp::NEG,
            Kind::Float(x) if x.0.is_sign_negative() => bp::NEG,
            _ => bp::ATOM,
        }
    }
}

/// `e`, in parentheses if it holds together less tightly than `min`.
struct At<'a>(&'a Expr, u8);

impl fmt::Display for At<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.power() < self.1 {
            write!(f, "({})", self.0)
        } else {
            write!(f, "{}", self.0)
        }
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            Kind::Null => write!(f, "NULL"),
            Kind::Bool(b) => write!(f, "{}", if *b { "TRUE" } else { "FALSE" }),
            Kind::Int(i) => write!(f, "{i}"),
            Kind::Float(x) => {
                write!(f, "{}", platodb_format::Value::Float(x.0))
            }
            Kind::Str(s) => write!(f, "{}", quote(s)),
            Kind::Bytes(b) => {
                write!(f, "X'")?;
                for byte in b {
                    write!(f, "{byte:02x}")?;
                }
                write!(f, "'")
            }
            Kind::Typed(t, s) => {
                write!(f, "{} {}", t.name.to_uppercase(), quote(s))
            }
            Kind::Param(n) => write!(f, "${n}"),
            Kind::Column(Some(t), c) => write!(f, "{t}.{c}"),
            Kind::Column(None, c) => write!(f, "{c}"),
            Kind::Unary(UnOp::Not, e) => write!(f, "NOT {}", At(e, bp::NOT)),
            Kind::Unary(op, e) => {
                let s = if *op == UnOp::Neg { "-" } else { "+" };
                // A number right after the sign would be read back as a
                // negative literal, and `--` starts a comment.
                let wrap = matches!(
                    e.kind,
                    Kind::Int(_)
                        | Kind::Float(_)
                        | Kind::Unary(UnOp::Neg | UnOp::Plus, _)
                ) || e.power() < bp::NEG;
                if wrap {
                    write!(f, "{s}({e})")
                } else {
                    write!(f, "{s}{e}")
                }
            }
            Kind::Binary(op, l, r) => {
                let (lp, rp) = binding(*op);
                // Comparisons do not chain (a < b < c is an error, as in
                // PostgreSQL), so a comparison inside one needs brackets
                // on either side.
                let lmin = if op.is_comparison() { rp } else { lp };
                write!(f, "{} {} {}", At(l, lmin), op.symbol(), At(r, rp))
            }
            Kind::IsNull(e, not) => {
                let n = if *not { "NOT " } else { "" };
                write!(f, "{} IS {n}NULL", At(e, bp::IS.0))
            }
            Kind::IsDistinct(l, r, not) => {
                let n = if *not { "NOT " } else { "" };
                write!(
                    f,
                    "{} IS {n}DISTINCT FROM {}",
                    At(l, bp::IS.0),
                    At(r, bp::IS.1)
                )
            }
            Kind::Cast(e, t, true) => {
                write!(f, "{}::{}", At(e, bp::CAST), t.name)
            }
            Kind::Cast(e, t, false) => write!(f, "CAST({e} AS {})", t.name),
            Kind::Call(name, args) => {
                let a: Vec<String> =
                    args.iter().map(|e| e.to_string()).collect();
                write!(f, "{name}({})", a.join(", "))
            }
            Kind::CountStar => write!(f, "count(*)"),
            Kind::Between(e, lo, hi, not) => {
                let n = if *not { "NOT " } else { "" };
                let (p, q) = (bp::RANGE.1, bp::ADD.0);
                write!(
                    f,
                    "{} {n}BETWEEN {} AND {}",
                    At(e, p),
                    At(lo, q),
                    At(hi, q)
                )
            }
            Kind::In(e, list, not) => {
                let n = if *not { "NOT " } else { "" };
                let l: Vec<String> =
                    list.iter().map(|e| e.to_string()).collect();
                write!(f, "{} {n}IN ({})", At(e, bp::RANGE.1), l.join(", "))
            }
            Kind::Like(e, p, not) => {
                let n = if *not { "NOT " } else { "" };
                let r = bp::RANGE.1;
                write!(f, "{} {n}LIKE {}", At(e, r), At(p, r))
            }
        }
    }
}

impl fmt::Display for Stmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stmt::Explain(s) => write!(f, "EXPLAIN {s}"),
            Stmt::ExplainPlan(s, false) => write!(f, "EXPLAIN QUERY PLAN {s}"),
            Stmt::ExplainPlan(s, true) => write!(f, "EXPLAIN ANALYZE {s}"),
            Stmt::Analyze(None) => write!(f, "ANALYZE"),
            Stmt::Analyze(Some(t)) => write!(f, "ANALYZE {t}"),
            Stmt::CreateTable(c) => {
                let mut parts: Vec<String> = c
                    .columns
                    .iter()
                    .map(|d| {
                        let pk =
                            if d.primary_key { " PRIMARY KEY" } else { "" };
                        let nn = if d.not_null { " NOT NULL" } else { "" };
                        format!("{} {}{nn}{pk}", d.name, d.ty.name)
                    })
                    .collect();
                if let Some(k) = &c.key {
                    let k: Vec<String> =
                        k.iter().map(|i| i.to_string()).collect();
                    parts.push(format!("PRIMARY KEY ({})", k.join(", ")));
                }
                write!(f, "CREATE TABLE {} ({})", c.name, parts.join(", "))
            }
            Stmt::Insert(i) => {
                write!(f, "INSERT INTO {}", i.table)?;
                if !i.columns.is_empty() {
                    let c: Vec<String> =
                        i.columns.iter().map(|c| c.to_string()).collect();
                    write!(f, " ({})", c.join(", "))?;
                }
                let rows: Vec<String> = i
                    .rows
                    .iter()
                    .map(|r| {
                        let v: Vec<String> =
                            r.iter().map(|e| e.to_string()).collect();
                        format!("({})", v.join(", "))
                    })
                    .collect();
                match &i.query {
                    Some(q) => write!(f, " {}", Stmt::Select((**q).clone())),
                    None => write!(f, " VALUES {}", rows.join(", ")),
                }
            }
            Stmt::CreateIndex(c) => {
                let u = if c.unique { "UNIQUE " } else { "" };
                let cols: Vec<String> = c
                    .columns
                    .iter()
                    .map(|(n, d)| {
                        format!("{n}{}", if *d { " DESC" } else { "" })
                    })
                    .collect();
                write!(
                    f,
                    "CREATE {u}INDEX {} ON {} ({})",
                    c.name,
                    c.table,
                    cols.join(", ")
                )
            }
            Stmt::Update(u) => {
                let set: Vec<String> =
                    u.set.iter().map(|(c, e)| format!("{c} = {e}")).collect();
                write!(f, "UPDATE {} SET {}", u.table, set.join(", "))?;
                if let Some(w) = &u.filter {
                    write!(f, " WHERE {w}")?;
                }
                Ok(())
            }
            Stmt::Delete(d) => {
                write!(f, "DELETE FROM {}", d.table)?;
                if let Some(w) = &d.filter {
                    write!(f, " WHERE {w}")?;
                }
                Ok(())
            }
            Stmt::Drop(n, index) => {
                let what = if *index { "INDEX" } else { "TABLE" };
                write!(f, "DROP {what} {n}")
            }
            Stmt::Select(s) => {
                let items: Vec<String> = s
                    .items
                    .iter()
                    .map(|i| match i {
                        Item::Star(_) => "*".to_string(),
                        Item::Expr { expr, alias: None } => expr.to_string(),
                        Item::Expr {
                            expr,
                            alias: Some(a),
                        } => format!("{expr} AS {a}"),
                    })
                    .collect();
                write!(f, "SELECT {}", items.join(", "))?;
                for it in &s.from {
                    match &it.join {
                        Join::First => write!(f, " FROM ")?,
                        Join::Comma => write!(f, ", ")?,
                        Join::Cross => write!(f, " CROSS JOIN ")?,
                        Join::On(_) => write!(f, " JOIN ")?,
                    }
                    write!(f, "{}", it.table.name)?;
                    if let Some(a) = &it.table.alias {
                        write!(f, " AS {a}")?;
                    }
                    if let Join::On(e) = &it.join {
                        write!(f, " ON {e}")?;
                    }
                }
                if let Some(w) = &s.filter {
                    write!(f, " WHERE {w}")?;
                }
                let list = |es: &[Expr]| {
                    es.iter().map(|e| e.to_string()).collect::<Vec<_>>()
                };
                if !s.group.is_empty() {
                    write!(f, " GROUP BY {}", list(&s.group).join(", "))?;
                }
                if let Some(h) = &s.having {
                    write!(f, " HAVING {h}")?;
                }
                if !s.order.is_empty() {
                    let o: Vec<String> = s
                        .order
                        .iter()
                        .map(|t| {
                            let d = if t.desc { " DESC" } else { "" };
                            let n = match t.nulls_first {
                                Some(true) => " NULLS FIRST",
                                Some(false) => " NULLS LAST",
                                None => "",
                            };
                            format!("{}{d}{n}", t.expr)
                        })
                        .collect();
                    write!(f, " ORDER BY {}", o.join(", "))?;
                }
                if let Some(l) = &s.limit {
                    write!(f, " LIMIT {l}")?;
                }
                if let Some(o) = &s.offset {
                    write!(f, " OFFSET {o}")?;
                }
                Ok(())
            }
        }
    }
}
