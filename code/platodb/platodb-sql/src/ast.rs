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
    /// `DROP TABLE name` (false) or `DROP INDEX name` (true). Chapter
    /// 22: several names, and `IF EXISTS` (the last bool), as pgbench
    /// writes `DROP TABLE IF EXISTS a, b, c, d`.
    Drop(Vec<Ident>, bool, bool),
    /// Chapter 15. `ANALYZE [table]`.
    Analyze(Option<Ident>),
    /// `EXPLAIN QUERY PLAN s` (false) or `EXPLAIN ANALYZE s` (true):
    /// the plan the planner chose, with its estimates, and for ANALYZE
    /// the counts of a run beside them.
    ExplainPlan(Box<Stmt>, bool),
    /// Chapter 16. `CREATE COLLECTION name`: a table of documents,
    /// `(id int PRIMARY KEY, doc json NOT NULL)`.
    CreateCollection(Ident),
    /// Chapter 17. `CREATE PROPERTY GRAPH`, or its short form `CREATE
    /// GRAPH g EDGE e FROM v TO w`.
    CreateGraph(CreateGraph),
    /// `DROP PROPERTY GRAPH name` (or `DROP GRAPH name`).
    DropGraph(Ident),
    /// Chapter 19. `ALTER TABLE name SET (layout = rows | columnar |
    /// auto)`.
    SetLayout(Ident, Ident),
    /// Chapter 22. `TRUNCATE [TABLE] a, b, ...`: every row gone.
    Truncate(Vec<Ident>),
    /// Chapter 22. `ALTER TABLE t ADD PRIMARY KEY (c, ...)`.
    AddPrimaryKey(Ident, Vec<Ident>),
    /// Chapter 22. A transaction block over several statements: `BEGIN`
    /// (or `START TRANSACTION`), `COMMIT` (or `END`), `ROLLBACK` (or
    /// `ABORT`).
    Txn(TxnStmt),
}

/// Chapter 22: the statements that open and close a transaction block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxnStmt {
    Begin,
    Commit,
    Rollback,
}

/// Chapter 17. `CREATE PROPERTY GRAPH name VERTEX TABLES (t [KEY (c)],
/// ...) EDGE TABLES (e [KEY (c, ...)] SOURCE KEY (c) REFERENCES t (c)
/// DESTINATION KEY (c) REFERENCES t (c), ...)`, SQL/PGQ's syntax as
/// PostgreSQL's (reverted) implementation wrote it; or `CREATE GRAPH name
/// EDGE e FROM v TO w, ...`, platodb's short form, which takes each key
/// from the tables' primary keys.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateGraph {
    pub name: Ident,
    pub form: GraphForm,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GraphForm {
    Full {
        vertices: Vec<VertexTable>,
        edges: Vec<EdgeTable>,
    },
    /// Each edge table with its source and destination vertex tables.
    Short(Vec<(Ident, Ident, Ident)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct VertexTable {
    pub table: Ident,
    pub key: Option<Vec<Ident>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeTable {
    pub table: Ident,
    pub key: Option<Vec<Ident>>,
    /// The edge's columns, the vertex table, and its columns.
    pub source: (Vec<Ident>, Ident, Vec<Ident>),
    pub destination: (Vec<Ident>, Ident, Vec<Ident>),
}

/// Chapter 17. `GRAPH_TABLE (g MATCH path [WHERE e] COLUMNS (e [AS n],
/// ...))`: a table whose rows are the matches of one path pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphTable {
    pub graph: Ident,
    /// Vertex, edge, vertex, ..., edge, vertex: one path pattern.
    pub path: Vec<Element>,
    pub filter: Option<Expr>,
    pub columns: Vec<(Expr, Option<Ident>)>,
}

/// One element of a path pattern: `(v IS users WHERE ...)` or
/// `-[e IS follows WHERE ...]->`.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub var: Option<Ident>,
    pub label: Option<Ident>,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Vertex(Pattern),
    /// An edge: true for `->` (left to right), false for `<-`; and its
    /// quantifier `{lo,hi}`, None for exactly one edge.
    Edge(Pattern, bool, Option<(u32, u32)>),
}

/// `CREATE [UNIQUE] INDEX name ON table (term [ASC|DESC], ...)`
#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndex {
    pub name: Ident,
    pub table: Ident,
    pub unique: bool,
    /// Each term, and true if it is descending. A term is a column, or
    /// (chapter 16) `JSON_VALUE(col, 'path' [RETURNING type])`: a path
    /// index.
    pub columns: Vec<(Expr, bool)>,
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
    /// Chapter 19: `WITH (layout = ...)`, if written.
    pub layout: Option<Ident>,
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
    /// Chapter 16: `JSON_TABLE(...)`, whose rows are the items of a
    /// path in a document; `name` is then `json_table`.
    pub json: Option<Box<JsonTable>>,
    /// Chapter 17: `GRAPH_TABLE(...)`, whose rows are the matches of a
    /// path pattern in a property graph; `name` is then `graph_table`.
    pub graph: Option<Box<GraphTable>>,
    /// Chapter 22: `generate_series(start, stop)`, whose rows are the
    /// integers from start to stop; `name` is then `generate_series`.
    pub series: Option<Box<(Expr, Expr)>>,
}

/// Chapter 16. `JSON_TABLE(doc, 'path' COLUMNS (col ..., ...))`.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonTable {
    pub doc: Expr,
    pub path: Str,
    pub columns: Vec<JtColumn>,
}

/// A column of JSON_TABLE: `n FOR ORDINALITY`, `n type [PATH 'p']`, or
/// `n type EXISTS [PATH 'p']`. Without PATH, the path is `$.n`.
#[derive(Debug, Clone, PartialEq)]
pub struct JtColumn {
    pub name: Ident,
    pub kind: JtKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JtKind {
    Ordinality,
    Value(TypeName, Option<Str>),
    Exists(TypeName, Option<Str>),
}

/// A string literal and where it was: a JSON path, whose errors point
/// into the SQL text.
#[derive(Debug, Clone, PartialEq)]
pub struct Str {
    pub text: String,
    pub pos: Pos,
}

/// Chapter 16: the SQL/JSON query functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonFunc {
    Value,
    Query,
    Exists,
}

/// JSON_QUERY's array wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrapper {
    Without,
    Conditional,
    Unconditional,
}

/// What a SQL/JSON function gives ON EMPTY or ON ERROR.
#[derive(Debug, Clone, PartialEq)]
pub enum Behavior {
    Null,
    Error,
    True,
    False,
    Unknown,
    EmptyArray,
    EmptyObject,
    Default(Box<Expr>),
}

/// `JSON_VALUE(doc, 'path' [RETURNING t] [b ON EMPTY] [b ON ERROR])`,
/// `JSON_QUERY(... [WITH [CONDITIONAL|UNCONDITIONAL] WRAPPER] ...)`,
/// `JSON_EXISTS(doc, 'path' [b ON ERROR])`.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonCall {
    pub func: JsonFunc,
    pub doc: Expr,
    pub path: Str,
    pub returning: Option<TypeName>,
    pub wrapper: Wrapper,
    pub on_empty: Option<Behavior>,
    pub on_error: Option<Behavior>,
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
    /// Chapter 16: JSON_VALUE, JSON_QUERY, JSON_EXISTS.
    Json(Box<JsonCall>),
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
pub const RESERVED: [&str; 41] = [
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
    // Chapter 24: `SELECT ALL x` and `count(ALL x)`, the default said
    // aloud (SQL's set quantifier); sqllogictest writes it often.
    "all",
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
            Kind::Json(j) => write!(f, "{j}"),
        }
    }
}

impl fmt::Display for Behavior {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Behavior::Null => write!(f, "NULL"),
            Behavior::Error => write!(f, "ERROR"),
            Behavior::True => write!(f, "TRUE"),
            Behavior::False => write!(f, "FALSE"),
            Behavior::Unknown => write!(f, "UNKNOWN"),
            Behavior::EmptyArray => write!(f, "EMPTY ARRAY"),
            Behavior::EmptyObject => write!(f, "EMPTY OBJECT"),
            Behavior::Default(e) => write!(f, "DEFAULT {e}"),
        }
    }
}

impl fmt::Display for JsonCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self.func {
            JsonFunc::Value => "JSON_VALUE",
            JsonFunc::Query => "JSON_QUERY",
            JsonFunc::Exists => "JSON_EXISTS",
        };
        write!(f, "{name}({}, {}", self.doc, quote(&self.path.text))?;
        if let Some(t) = &self.returning {
            write!(f, " RETURNING {}", t.name)?;
        }
        match self.wrapper {
            Wrapper::Without => {}
            Wrapper::Conditional => write!(f, " WITH CONDITIONAL WRAPPER")?,
            Wrapper::Unconditional => write!(f, " WITH WRAPPER")?,
        }
        if let Some(b) = &self.on_empty {
            write!(f, " {b} ON EMPTY")?;
        }
        if let Some(b) = &self.on_error {
            write!(f, " {b} ON ERROR")?;
        }
        write!(f, ")")
    }
}

impl fmt::Display for JsonTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cols: Vec<String> = self
            .columns
            .iter()
            .map(|c| {
                let path = |p: &Option<Str>| match p {
                    Some(p) => format!(" PATH {}", quote(&p.text)),
                    None => String::new(),
                };
                match &c.kind {
                    JtKind::Ordinality => format!("{} FOR ORDINALITY", c.name),
                    JtKind::Value(t, p) => {
                        format!("{} {}{}", c.name, t.name, path(p))
                    }
                    JtKind::Exists(t, p) => {
                        format!("{} {} EXISTS{}", c.name, t.name, path(p))
                    }
                }
            })
            .collect();
        write!(
            f,
            "JSON_TABLE({}, {} COLUMNS ({}))",
            self.doc,
            quote(&self.path.text),
            cols.join(", ")
        )
    }
}

fn idents(v: &[Ident]) -> String {
    v.iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

impl fmt::Display for CreateGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.form {
            GraphForm::Short(es) => {
                let e: Vec<String> = es
                    .iter()
                    .map(|(e, v, w)| format!("EDGE {e} FROM {v} TO {w}"))
                    .collect();
                write!(f, "CREATE GRAPH {} {}", self.name, e.join(", "))
            }
            GraphForm::Full { vertices, edges } => {
                let key = |k: &Option<Vec<Ident>>| match k {
                    Some(k) => format!(" KEY ({})", idents(k)),
                    None => String::new(),
                };
                let vs: Vec<String> = vertices
                    .iter()
                    .map(|v| format!("{}{}", v.table, key(&v.key)))
                    .collect();
                let end = |(c, t, k): &(Vec<Ident>, Ident, Vec<Ident>)| {
                    format!(
                        "KEY ({}) REFERENCES {t} ({})",
                        idents(c),
                        idents(k)
                    )
                };
                let es: Vec<String> = edges
                    .iter()
                    .map(|e| {
                        format!(
                            "{}{} SOURCE {} DESTINATION {}",
                            e.table,
                            key(&e.key),
                            end(&e.source),
                            end(&e.destination)
                        )
                    })
                    .collect();
                write!(
                    f,
                    "CREATE PROPERTY GRAPH {} VERTEX TABLES ({}) EDGE TABLES \
                     ({})",
                    self.name,
                    vs.join(", "),
                    es.join(", ")
                )
            }
        }
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if let Some(v) = &self.var {
            parts.push(v.to_string());
        }
        if let Some(l) = &self.label {
            parts.push(format!("IS {l}"));
        }
        if let Some(w) = &self.filter {
            parts.push(format!("WHERE {w}"));
        }
        write!(f, "{}", parts.join(" "))
    }
}

impl fmt::Display for GraphTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GRAPH_TABLE ({} MATCH ", self.graph)?;
        for e in &self.path {
            match e {
                Element::Vertex(p) => write!(f, "({p})")?,
                Element::Edge(p, right, q) => {
                    let plain = p.var.is_none()
                        && p.label.is_none()
                        && p.filter.is_none();
                    match (plain, right) {
                        (true, true) => write!(f, "->")?,
                        (true, false) => write!(f, "<-")?,
                        (false, true) => write!(f, "-[{p}]->")?,
                        (false, false) => write!(f, "<-[{p}]-")?,
                    }
                    match q {
                        Some((lo, hi)) if lo == hi => write!(f, "{{{lo}}}")?,
                        Some((lo, hi)) => write!(f, "{{{lo},{hi}}}")?,
                        None => {}
                    }
                }
            }
        }
        if let Some(w) = &self.filter {
            write!(f, " WHERE {w}")?;
        }
        let cols: Vec<String> = self
            .columns
            .iter()
            .map(|(e, a)| match a {
                Some(a) => format!("{e} AS {a}"),
                None => e.to_string(),
            })
            .collect();
        write!(f, " COLUMNS ({}))", cols.join(", "))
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
            Stmt::CreateCollection(n) => write!(f, "CREATE COLLECTION {n}"),
            Stmt::CreateGraph(c) => write!(f, "{c}"),
            Stmt::DropGraph(n) => write!(f, "DROP PROPERTY GRAPH {n}"),
            Stmt::SetLayout(t, l) => {
                write!(f, "ALTER TABLE {t} SET (layout = {l})")
            }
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
                write!(f, "CREATE TABLE {} ({})", c.name, parts.join(", "))?;
                if let Some(l) = &c.layout {
                    write!(f, " WITH (layout = {l})")?;
                }
                Ok(())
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
            Stmt::Drop(ns, index, if_exists) => {
                let what = if *index { "INDEX" } else { "TABLE" };
                let ie = if *if_exists { " IF EXISTS" } else { "" };
                let ns: Vec<String> =
                    ns.iter().map(|n| n.to_string()).collect();
                write!(f, "DROP {what}{ie} {}", ns.join(", "))
            }
            Stmt::Truncate(ns) => {
                let ns: Vec<String> =
                    ns.iter().map(|n| n.to_string()).collect();
                write!(f, "TRUNCATE {}", ns.join(", "))
            }
            Stmt::AddPrimaryKey(t, cs) => {
                let cs: Vec<String> =
                    cs.iter().map(|n| n.to_string()).collect();
                write!(f, "ALTER TABLE {t} ADD PRIMARY KEY ({})", cs.join(", "))
            }
            Stmt::Txn(TxnStmt::Begin) => write!(f, "BEGIN"),
            Stmt::Txn(TxnStmt::Commit) => write!(f, "COMMIT"),
            Stmt::Txn(TxnStmt::Rollback) => write!(f, "ROLLBACK"),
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
                    match (&it.table.json, &it.table.graph, &it.table.series) {
                        (Some(j), ..) => write!(f, "{j}")?,
                        (None, Some(g), _) => write!(f, "{g}")?,
                        (None, None, Some(s)) => {
                            write!(f, "generate_series({}, {})", s.0, s.1)?
                        }
                        (None, None, None) => write!(f, "{}", it.table.name)?,
                    }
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
