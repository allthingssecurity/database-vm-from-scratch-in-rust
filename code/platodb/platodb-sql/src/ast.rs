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

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    CreateTable(CreateTable),
    Insert(Insert),
    Select(Select),
    Explain(Box<Stmt>),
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Select {
    pub items: Vec<Item>,
    pub from: Option<TableRef>,
    pub filter: Option<Expr>,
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
        _ => bp::CMP,
    }
}

/// SQL's reserved words that a name must not be without quotes.
pub const RESERVED: [&str; 20] = [
    "and", "as", "cast", "create", "distinct", "explain", "false", "from",
    "insert", "into", "is", "not", "null", "or", "primary", "select", "table",
    "true", "values", "where",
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
        }
    }
}

impl fmt::Display for Stmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stmt::Explain(s) => write!(f, "EXPLAIN {s}"),
            Stmt::CreateTable(c) => {
                let mut parts: Vec<String> = c
                    .columns
                    .iter()
                    .map(|d| {
                        let pk =
                            if d.primary_key { " PRIMARY KEY" } else { "" };
                        format!("{} {}{pk}", d.name, d.ty.name)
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
                write!(f, " VALUES {}", rows.join(", "))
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
                if let Some(t) = &s.from {
                    write!(f, " FROM {}", t.name)?;
                    if let Some(a) = &t.alias {
                        write!(f, " AS {a}")?;
                    }
                }
                if let Some(w) = &s.filter {
                    write!(f, " WHERE {w}")?;
                }
                Ok(())
            }
        }
    }
}
