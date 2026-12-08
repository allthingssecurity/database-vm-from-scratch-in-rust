//! platodb's SQL front end (chapter 13): SQL text in, a program of the
//! VM out, through four steps.
//!
//! 1. The lexer (`lexer`) cuts the text into tokens.
//! 2. The parser (`parser`) builds a tree (`ast`): recursive descent for
//!    statements, Pratt parsing for expressions.
//! 3. The binder (`bind`) resolves names against the catalog and types
//!    every expression.
//! 4. The generator (`codegen`) writes the program, which the VM verifies and
//!    runs like any other: there is no second interpreter for SQL.
//!
//! `CREATE TABLE` is not a program: it compiles to a host operation that
//! makes a keyspace and records the table's definition (spec 13.4).
//!
//! Chapter 14: indexes (`index`), CREATE INDEX and DROP (host
//! operations too), UPDATE and DELETE (`write`), and the query stages
//! after the scan: GROUP BY, ORDER BY, LIMIT (`query`).
//!
//! Chapter 15: joins, ANALYZE and its statistics (`stats`), and the
//! planner that chooses access paths, join order and join methods by
//! estimated cost (`plan`).
//!
//! Chapter 16: documents (`json`). Chapter 17: property graphs over
//! tables, and GRAPH_TABLE's patterns (`graph`).
#![forbid(unsafe_code)]

pub mod ast;
pub mod bind;
pub mod codegen;
pub mod graph;
pub mod index;
pub mod json;
pub mod lexer;
pub mod parser;
pub mod plan;
pub mod query;
pub mod stats;
pub mod table;
pub mod write;

pub use index::Index;
pub use parser::{parse, split};
pub use query::Schema;
pub use table::Table;

use ast::{Kind, Stmt};
use bind::{Binder, TExpr, undetermined};
use codegen::{Gen, READ};
use platodb_store::columns;
use platodb_vm::op::Op;
use platodb_vm::program::{Program, Type};
use std::fmt;

/// An error in a statement: a SQLSTATE, PostgreSQL's message where it
/// has one, and the byte offset in the text it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlError {
    pub code: &'static str,
    pub msg: String,
    pub pos: Option<usize>,
}

impl SqlError {
    pub fn new(
        code: &'static str,
        msg: impl Into<String>,
        pos: usize,
    ) -> SqlError {
        SqlError {
            code,
            msg: msg.into(),
            pos: Some(pos),
        }
    }

    /// psql's way of showing where: the line of the statement, and a
    /// caret under the character the error is about.
    pub fn caret(&self, src: &str) -> Option<String> {
        let pos = self.pos?.min(src.len());
        let start = src[..pos].rfind('\n').map_or(0, |i| i + 1);
        let end = src[pos..].find('\n').map_or(src.len(), |i| pos + i);
        let n = src[..start].matches('\n').count() + 1;
        let head = format!("LINE {n}: ");
        let col = head.chars().count() + src[start..pos].chars().count();
        Some(format!("{head}{}\n{}^", &src[start..end], " ".repeat(col)))
    }
}

impl fmt::Display for SqlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error {}: {}", self.code, self.msg)
    }
}

impl std::error::Error for SqlError {}

/// What the catalog says about a name.
pub enum Lookup {
    Missing,
    /// A keyspace with no table definition (made by the kv front end).
    Keyspace,
    /// A table: its definition, the `CREATE TABLE` text, the
    /// definitions of its indexes (chapter 14), and its rows of
    /// `platodb_stat` (chapter 15), empty if it was never analyzed.
    Table(String, Vec<String>, Vec<Vec<platodb_format::Value>>),
    /// An index (chapter 14): the name of its table.
    Index(String),
    /// A property graph (chapter 17): its definition, from its row of
    /// `platodb_graph`.
    Graph(String),
    /// Chapter 19: a table's column copy; the name of its table.
    Columns(String),
}

/// An index to make (chapter 14): the keyspace's schema, the definition
/// to keep, and the table and index the host needs to fill it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewIndex {
    pub name: String,
    pub table: String,
    pub key_types: String,
    pub definition: String,
}

/// A table to make: the keyspace's schema and the definition to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTable {
    pub name: String,
    pub key_types: String,
    pub value_types: String,
    pub definition: String,
}

#[derive(Debug, Clone)]
pub enum Compiled {
    Program(Program),
    CreateTable(NewTable),
    Explain(Box<Compiled>),
    /// Chapter 14: host operations too.
    CreateIndex(NewIndex),
    /// Keyspaces to drop, in one transaction: a table and its indexes,
    /// or one index. The text says what was dropped.
    Drop(Vec<String>, String),
    /// Chapter 15: ANALYZE these tables (a host operation).
    Analyze(Vec<String>),
    /// EXPLAIN QUERY PLAN (false) or EXPLAIN ANALYZE (true): the program
    /// and the plan's lines.
    Plan(Program, Vec<PlanLine>, bool),
    /// Chapter 17: a property graph to make, and one to drop (host
    /// operations: a row of `platodb_graph` written or deleted).
    CreateGraph(graph::NewGraph),
    DropGraph(String),
    /// Chapter 19: ALTER TABLE ... SET (layout = ...), a host operation:
    /// the table's new definition, kept in the catalog, and whether it
    /// has a column copy now.
    SetLayout(SetLayout),
}

/// Chapter 19: a table's layout to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetLayout {
    pub table: String,
    pub layout: table::Layout,
    pub definition: String,
    pub copy: Option<String>,
}

/// Chapter 19: how a compiled statement uses a table, for the host's
/// layout policy: a scan of all its rows (with the planner's estimate
/// of their number, and whether it read the column copy), or a write.
#[derive(Debug, Clone, PartialEq)]
pub enum Use {
    Scan { rows: f64, columns: bool },
    Write,
}

/// The uses the last compiled statement made of each table.
pub fn take_usage() -> Vec<(String, Use)> {
    USAGE.with(|u| u.take())
}

pub(crate) fn note_use(table: &str, u: Use) {
    USAGE.with(|x| x.borrow_mut().push((table.to_string(), u)));
}

/// One line of EXPLAIN QUERY PLAN: what a step does, its estimates, and
/// the instruction that runs once per row the step hands on, whose
/// count EXPLAIN ANALYZE prints beside the estimate.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanLine {
    pub text: String,
    pub est: String,
    pub pc: Option<u32>,
}

pub type Catalog<'a> = dyn FnMut(&str) -> Result<Lookup, SqlError> + 'a;

/// Compiles one statement.
pub fn compile(sql: &str, cat: &mut Catalog<'_>) -> Result<Compiled, SqlError> {
    compile_with(sql, cat, &plan::Options::default())
}

/// Compiles one statement with the planner's options of the host
/// (chapter 15): its query memory and the join methods it may use.
pub fn compile_with(
    sql: &str,
    cat: &mut Catalog<'_>,
    opts: &plan::Options,
) -> Result<Compiled, SqlError> {
    USAGE.with(|u| u.borrow_mut().clear());
    statement(&parse(sql)?, cat, opts)
}

fn statement(
    s: &Stmt,
    cat: &mut Catalog<'_>,
    opts: &plan::Options,
) -> Result<Compiled, SqlError> {
    match s {
        Stmt::Explain(s) => {
            Ok(Compiled::Explain(Box::new(statement(s, cat, opts)?)))
        }
        Stmt::ExplainPlan(s, analyze) => {
            PLAN.with(|l| l.borrow_mut().clear());
            match statement(s, cat, opts)? {
                Compiled::Program(p) => {
                    let lines = PLAN.with(|l| l.take());
                    Ok(Compiled::Plan(p, lines, *analyze))
                }
                other => Ok(Compiled::Explain(Box::new(other))),
            }
        }
        Stmt::Analyze(t) => {
            let names = match t {
                Some(t) => {
                    schema(t, cat)?;
                    vec![t.name.clone()]
                }
                None => Vec::new(),
            };
            Ok(Compiled::Analyze(names))
        }
        // Chapter 16: a collection is a table of documents, by id.
        Stmt::CreateCollection(n) => {
            let def = format!(
                "CREATE TABLE {n} (id int PRIMARY KEY, doc json NOT NULL)"
            );
            match parse(&def)? {
                Stmt::CreateTable(mut c) => {
                    c.name.pos = n.pos;
                    statement(&Stmt::CreateTable(c), cat, opts)
                }
                _ => unreachable!("a CREATE TABLE"),
            }
        }
        // Chapter 17: a graph is a definition over tables that exist.
        Stmt::CreateGraph(c) => {
            graph::create(c, cat).map(Compiled::CreateGraph)
        }
        Stmt::DropGraph(n) => {
            graph::lookup(n, cat)?;
            Ok(Compiled::DropGraph(n.name.clone()))
        }
        Stmt::SetLayout(t, l) => {
            let mut s = schema(t, cat)?;
            s.table.layout = table::Layout::parse(l)?;
            Ok(Compiled::SetLayout(SetLayout {
                table: s.table.name.clone(),
                layout: s.table.layout,
                definition: s.table.definition(),
                copy: s.copy,
            }))
        }
        Stmt::CreateTable(c) => {
            let t = Table::new(c)?;
            // SQLite reports an existing table when the statement is
            // prepared; so do we (the store checks again when it runs).
            if !matches!(cat(&t.name)?, Lookup::Missing) {
                return Err(SqlError::new(
                    "42P07",
                    format!("table \"{}\" already exists", t.name),
                    c.name.pos.0,
                ));
            }
            Ok(Compiled::CreateTable(NewTable {
                name: t.name.clone(),
                key_types: t.key_types(),
                value_types: t.value_types(),
                definition: t.definition(),
            }))
        }
        Stmt::Insert(i) => write::insert(i, cat, opts).map(Compiled::Program),
        Stmt::Select(s) => select(s, cat, opts).map(Compiled::Program),
        Stmt::Update(u) => write::update(u, cat).map(Compiled::Program),
        Stmt::Delete(d) => write::delete(d, cat).map(Compiled::Program),
        Stmt::CreateIndex(c) => {
            let mut s = schema(&c.table, cat)?;
            if !matches!(cat(&c.name.name)?, Lookup::Missing) {
                return Err(SqlError::new(
                    "42P07",
                    format!("relation \"{}\" already exists", c.name.name),
                    c.name.pos.0,
                ));
            }
            let ix = Index::new(c, &mut s.table)?;
            Ok(Compiled::CreateIndex(NewIndex {
                name: ix.name.clone(),
                table: s.table.name.clone(),
                key_types: ix.key_types(&s.table),
                definition: ix.definition(&s.table),
            }))
        }
        Stmt::Drop(name, index) => match (cat(&name.name)?, index) {
            (Lookup::Table(_, ixs, _), false) => {
                let mut names = vec![name.name.clone()];
                for d in ixs {
                    if let Ok(Stmt::CreateIndex(c)) = parse(&d) {
                        names.push(c.name.name);
                    } else if columns::copy_of(&d).is_some() {
                        // Chapter 19: its column copy goes with it.
                        names.push(columns::copy_name(&name.name));
                    }
                }
                Ok(Compiled::Drop(
                    names,
                    format!("dropped table {}", name.name),
                ))
            }
            (Lookup::Index(_), true) => Ok(Compiled::Drop(
                vec![name.name.clone()],
                format!("dropped index {}", name.name),
            )),
            (Lookup::Missing, _) => {
                let what = if *index { "index" } else { "table" };
                Err(SqlError::new(
                    "42P01",
                    format!("{what} \"{}\" does not exist", name.name),
                    name.pos.0,
                ))
            }
            (_, _) => {
                let what = if *index { "an index" } else { "a table" };
                Err(SqlError::new(
                    "42809",
                    format!("\"{}\" is not {what}", name.name),
                    name.pos.0,
                ))
            }
        },
    }
}

/// A table and its indexes, from the catalog.
pub fn schema(
    name: &ast::Ident,
    cat: &mut Catalog<'_>,
) -> Result<Schema, SqlError> {
    match cat(&name.name)? {
        Lookup::Table(def, ixs, st) => {
            let mut table = Table::parse(&def)?;
            // Chapter 19: the host lists the column copy's definition
            // among the indexes', as the catalog keeps both alike.
            let copy = ixs
                .iter()
                .any(|d| columns::copy_of(d).is_some())
                .then(|| columns::copy_name(&table.name));
            let indexes = ixs
                .iter()
                .filter(|d| columns::copy_of(d).is_none())
                .map(|d| Index::parse(d, &mut table))
                .collect::<Result<_, _>>()?;
            let stats = stats::read(&table, &st);
            Ok(Schema {
                table,
                indexes,
                stats,
                copy,
            })
        }
        Lookup::Columns(t) => Err(SqlError::new(
            "42809",
            format!(
                "\"{}\" is the column copy of table \"{t}\", not a table",
                name.name
            ),
            name.pos.0,
        )),
        Lookup::Index(_) => Err(SqlError::new(
            "42809",
            format!("\"{}\" is an index, not a table", name.name),
            name.pos.0,
        )),
        Lookup::Graph(_) => Err(SqlError::new(
            "42809",
            format!(
                "\"{}\" is a property graph, not a table: read it with \
                 GRAPH_TABLE",
                name.name
            ),
            name.pos.0,
        )),
        Lookup::Keyspace => Err(SqlError::new(
            "42809",
            format!("\"{}\" is a keyspace, not a table", name.name),
            name.pos.0,
        )),
        Lookup::Missing => Err(SqlError::new(
            "42P01",
            format!("table \"{}\" does not exist", name.name),
            name.pos.0,
        )),
    }
}

/// Every parameter must have a type by the end of binding.
pub(crate) fn param_types(b: &Binder<'_>) -> Result<Vec<Type>, SqlError> {
    b.params
        .iter()
        .enumerate()
        .map(|(i, t)| t.ok_or_else(|| undetermined(i as u32 + 1, ast::Pos(0))))
        .collect()
}

/// The name a result column gets: its alias, its column's name, the
/// function's name, or PostgreSQL's `?column?`.
pub(crate) fn result_name(e: &ast::Expr) -> String {
    match &e.kind {
        Kind::Column(_, c) => c.name.clone(),
        Kind::Call(f, _) => f.name.clone(),
        Kind::CountStar => "count".into(),
        Kind::Cast(a, t, _) => match result_name(a).as_str() {
            "?column?" => t.name.clone(),
            n => n.to_string(),
        },
        Kind::Typed(t, _) => t.name.clone(),
        // PostgreSQL's names for the SQL/JSON functions' columns.
        Kind::Json(j) => match j.func {
            ast::JsonFunc::Value => "json_value",
            ast::JsonFunc::Query => "json_query",
            ast::JsonFunc::Exists => "json_exists",
        }
        .into(),
        _ => "?column?".into(),
    }
}

/// The parts of a WHERE clause joined by AND: a row is kept when every
/// one is true.
pub(crate) fn conjuncts(e: TExpr, out: &mut Vec<TExpr>) {
    match e {
        TExpr::Binary(Op::And, a, b, _) => {
            conjuncts(*a, out);
            conjuncts(*b, out);
        }
        e => out.push(e),
    }
}

thread_local! {
    /// The plan lines of the statement being compiled: `generate` and
    /// the writes leave them here for EXPLAIN QUERY PLAN.
    pub(crate) static PLAN: std::cell::RefCell<Vec<PlanLine>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static USAGE: std::cell::RefCell<Vec<(String, Use)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn select(
    s: &ast::Select,
    cat: &mut Catalog<'_>,
    opts: &plan::Options,
) -> Result<Program, SqlError> {
    let q = query::bind(s, cat, Vec::new())?;
    let params: Vec<Type> = q
        .params
        .iter()
        .enumerate()
        .map(|(i, t)| t.ok_or_else(|| undetermined(i as u32 + 1, ast::Pos(0))))
        .collect::<Result<_, _>>()?;
    // A join's program is named after its tables, in FROM's order.
    let name = match q.tables.is_empty() {
        false => {
            let ts: Vec<&str> =
                q.tables.iter().map(|t| t.0.table.name.as_str()).collect();
            format!("select.{}", ts.join("."))
        }
        true => "select".to_string(),
    };
    let mut g = Gen::new(name);
    g.opts = *opts;
    g.params = g.regs(&params, true);
    for (n, e) in &q.items {
        g.result(n, e.ty());
    }
    let n = q.items.len() as u32;
    let mut emit = |g: &mut Gen, out: u32| {
        g.op(Op::Emit, [out, n, 0]);
    };
    query::generate(&mut g, &q, READ, false, &mut |_| {}, &mut emit);
    Ok(g.finish())
}
