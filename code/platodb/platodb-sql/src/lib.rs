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
#![forbid(unsafe_code)]

pub mod ast;
pub mod bind;
pub mod codegen;
pub mod lexer;
pub mod parser;
pub mod table;

pub use parser::{parse, split};
pub use table::Table;

use ast::{Item, Kind, Select, Stmt};
use bind::{Binder, Scope, TExpr, coerce, undetermined};
use codegen::{Gen, READ, WRITE};
use platodb_format::{Value, row};
use platodb_vm::op::Op;
use platodb_vm::program::{Mode, Program, Type};
use std::fmt;
use table::Place;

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
    /// A table: its definition, the `CREATE TABLE` text.
    Table(String),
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
}

pub type Catalog<'a> = dyn FnMut(&str) -> Result<Lookup, SqlError> + 'a;

/// Compiles one statement.
pub fn compile(sql: &str, cat: &mut Catalog<'_>) -> Result<Compiled, SqlError> {
    statement(&parse(sql)?, cat)
}

fn statement(s: &Stmt, cat: &mut Catalog<'_>) -> Result<Compiled, SqlError> {
    match s {
        Stmt::Explain(s) => Ok(Compiled::Explain(Box::new(statement(s, cat)?))),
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
        Stmt::Insert(i) => insert(i, cat).map(Compiled::Program),
        Stmt::Select(s) => select(s, cat).map(Compiled::Program),
    }
}

fn table(name: &ast::Ident, cat: &mut Catalog<'_>) -> Result<Table, SqlError> {
    match cat(&name.name)? {
        Lookup::Table(def) => Table::parse(&def),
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
fn param_types(b: &Binder<'_>) -> Result<Vec<Type>, SqlError> {
    b.params
        .iter()
        .enumerate()
        .map(|(i, t)| t.ok_or_else(|| undetermined(i as u32 + 1, ast::Pos(0))))
        .collect()
}

fn insert(i: &ast::Insert, cat: &mut Catalog<'_>) -> Result<Program, SqlError> {
    let t = table(&i.table, cat)?;
    // The target columns: those named, or all of them in order.
    let mut target: Vec<usize> = Vec::new();
    for c in &i.columns {
        let n = t.columns.iter().position(|x| x.name == c.name).ok_or_else(
            || {
                SqlError::new(
                    "42703",
                    format!(
                        "column \"{}\" of table \"{}\" does not exist",
                        c.name, t.name
                    ),
                    c.pos.0,
                )
            },
        )?;
        if target.contains(&n) {
            return Err(SqlError::new(
                "42701",
                format!("column \"{}\" specified more than once", c.name),
                c.pos.0,
            ));
        }
        target.push(n);
    }
    // No column list: the first columns, as many as the first row has
    // values (PostgreSQL's rule; the others are NULL).
    if target.is_empty() {
        let n = i.rows[0].len().min(t.columns.len());
        target = (0..n).collect();
    }
    let mut b = Binder {
        scope: Scope { table: None },
        params: Vec::new(),
    };
    let mut rows: Vec<Vec<TExpr>> = Vec::new();
    for r in &i.rows {
        if r.len() != i.rows[0].len() {
            return Err(SqlError::new(
                "42601",
                "VALUES lists must all be the same length",
                r.first().map_or(0, |e| e.pos.0),
            ));
        }
        if r.len() != target.len() {
            let (more, at) = if r.len() > target.len() {
                ("expressions than target columns", r[target.len()].pos.0)
            } else {
                // The caret under the first column with no value.
                ("target columns than expressions", i.columns[r.len()].pos.0)
            };
            return Err(SqlError::new(
                "42601",
                format!("INSERT has more {more}"),
                at,
            ));
        }
        let mut out = Vec::new();
        for (e, &c) in r.iter().zip(&target) {
            let col = &t.columns[c];
            let v = b.bind(e, Some(col.ty))?;
            let v = coerce(v, col.ty, e.pos).map_err(|_| {
                SqlError::new(
                    "42804",
                    format!(
                        "column \"{}\" is of type {} but expression is \
                         of type {}",
                        col.name,
                        col.ty.name(),
                        b.natural(e).ok().flatten().unwrap_or(col.ty).name()
                    ),
                    e.pos.0,
                )
            })?;
            out.push(v);
        }
        rows.push(out);
    }
    let params = param_types(&b)?;
    let mut g = Gen::new(format!("insert.{}", t.name));
    g.params = g.regs(&params, true);
    let key_types: Vec<Type> = t.key.iter().map(|&k| t.columns[k].ty).collect();
    let vals = t.value_columns();
    let val_types: Vec<Type> = vals.iter().map(|&v| t.columns[v].ty).collect();
    let k0 = g.regs(&key_types, false);
    let v0 = g.regs(&val_types, false);
    let (key, row_reg) = (g.reg(Type::Bytes), g.reg(Type::Bytes));
    let c = g.cursor(&t.name, Mode::Write);
    g.op(Op::Begin, [WRITE, 0, 0]);
    g.op(Op::Open, [c, 0, 0]);
    // A table of key columns only stores the empty row, a constant.
    if vals.is_empty() {
        let k = g.konst(Value::Bytes(row::encode(&[])));
        g.op(Op::Load, [row_reg, k, 0]);
    }
    for r in &rows {
        for (e, &col) in r.iter().zip(&target) {
            let dst = match t.place(col) {
                Place::Key(n) => k0 + n,
                Place::Value(n) => v0 + n,
            };
            g.compute(e, dst);
        }
        g.op(Op::MakeKey, [key, k0, key_types.len() as u32]);
        if !vals.is_empty() {
            g.op(Op::MakeRow, [row_reg, v0, vals.len() as u32]);
        }
        // `insert`, not `put`: a second row with the same key is an
        // error (23505), as a primary key promises.
        g.op(Op::Insert, [c, key, row_reg]);
    }
    g.op(Op::Halt, [0, 0, 0]);
    Ok(g.p)
}

/// The name a result column gets: its alias, its column's name, the
/// function's name, or PostgreSQL's `?column?`.
fn result_name(e: &ast::Expr) -> String {
    match &e.kind {
        Kind::Column(_, c) => c.name.clone(),
        Kind::Call(f, _) => f.name.clone(),
        Kind::Cast(a, t, _) => match result_name(a).as_str() {
            "?column?" => t.name.clone(),
            n => n.to_string(),
        },
        Kind::Typed(t, _) => t.name.clone(),
        _ => "?column?".into(),
    }
}

/// The parts of a WHERE clause joined by AND: a row is kept when every
/// one is true.
fn conjuncts(e: TExpr, out: &mut Vec<TExpr>) {
    match e {
        TExpr::Binary(Op::And, a, b, _) => {
            conjuncts(*a, out);
            conjuncts(*b, out);
        }
        e => out.push(e),
    }
}

fn select(s: &Select, cat: &mut Catalog<'_>) -> Result<Program, SqlError> {
    let t = match &s.from {
        Some(f) => Some(table(&f.name, cat)?),
        None => None,
    };
    let called = s
        .from
        .as_ref()
        .map(|f| f.alias.as_ref().unwrap_or(&f.name).name.clone());
    let mut b = Binder {
        scope: Scope {
            table: t.as_ref().zip(called),
        },
        params: Vec::new(),
    };
    // The items, with `*` spelled out as the table's columns.
    let mut items: Vec<(String, TExpr)> = Vec::new();
    for it in &s.items {
        match it {
            Item::Star(at) => {
                let Some(t) = &t else {
                    return Err(SqlError::new(
                        "42601",
                        "SELECT * with no tables specified is not valid",
                        at.0,
                    ));
                };
                for (i, c) in t.columns.iter().enumerate() {
                    items.push((c.name.clone(), TExpr::Column(i, c.ty)));
                }
            }
            Item::Expr { expr, alias } => {
                // An item with no type of its own (`SELECT $1`, `SELECT
                // NULL`) is text, as PostgreSQL resolves it.
                let want = match b.natural(expr)? {
                    None => Some(Type::Text),
                    Some(_) => None,
                };
                let name = alias
                    .as_ref()
                    .map_or_else(|| result_name(expr), |a| a.name.clone());
                items.push((name, b.bind(expr, want)?));
            }
        }
    }
    let filter = match &s.filter {
        Some(w) => {
            let e = b.bind(w, Some(Type::Bool))?;
            if e.ty() != Type::Bool {
                return Err(SqlError::new(
                    "42804",
                    format!(
                        "argument of WHERE must be type bool, not type {}",
                        e.ty().name()
                    ),
                    w.pos.0,
                ));
            }
            let mut c = Vec::new();
            conjuncts(e, &mut c);
            c
        }
        None => Vec::new(),
    };
    let params = param_types(&b)?;
    let name = match &t {
        Some(t) => format!("select.{}", t.name),
        None => "select".to_string(),
    };
    let mut g = Gen::new(name);
    g.params = g.regs(&params, true);
    let out_types: Vec<Type> = items.iter().map(|i| i.1.ty()).collect();
    let out = g.regs(&out_types, false);
    for (n, e) in &items {
        g.result(n, e.ty());
    }
    let Some(t) = t else {
        // No table: no transaction, no loop, one row.
        for (i, (_, e)) in items.iter().enumerate() {
            g.compute(e, out + i as u32);
        }
        g.op(Op::Emit, [out, items.len() as u32, 0]);
        g.op(Op::Halt, [0, 0, 0]);
        return Ok(g.p);
    };
    scan(&mut g, &t, &items, filter, out)?;
    Ok(g.p)
}

/// The loop over the table (or the one seek), the WHERE test, the items
/// and `emit`.
fn scan(
    g: &mut Gen,
    t: &Table,
    items: &[(String, TExpr)],
    filter: Vec<TExpr>,
    out: u32,
) -> Result<(), SqlError> {
    g.home = vec![None; t.columns.len()];
    // An item that is a bare column is loaded straight into its place in
    // the output row.
    for (i, (_, e)) in items.iter().enumerate() {
        if let TExpr::Column(c, _) = e
            && g.home[*c].is_none()
        {
            g.home[*c] = Some(out + i as u32);
        }
    }
    // The key lookup: WHERE gives every key column as `col = value`,
    // with a value that reads no column.
    let mut keyed: Vec<Option<TExpr>> = vec![None; t.key.len()];
    let mut rest = Vec::new();
    for c in filter {
        match key_part(&c, t) {
            Some((k, v)) if keyed[k].is_none() => keyed[k] = Some(v),
            _ => rest.push(c),
        }
    }
    let seek = keyed.iter().all(Option::is_some);
    if !seek {
        // Not a lookup: the parts taken out go back into the test.
        for (k, v) in keyed.into_iter().enumerate() {
            if let Some(v) = v {
                let col = t.key[k];
                rest.insert(
                    0,
                    TExpr::Binary(
                        Op::Eq,
                        Box::new(TExpr::Column(col, t.columns[col].ty)),
                        Box::new(v),
                        Type::Bool,
                    ),
                );
            }
        }
        keyed = Vec::new();
    }
    // The columns the test reads, then all the columns the row needs.
    let mut used = Vec::new();
    for c in &rest {
        c.columns(&mut used);
    }
    let first_phase = used.clone();
    for (_, e) in items {
        e.columns(&mut used);
    }
    for &c in &used {
        if g.home[c].is_none() {
            g.home[c] = Some(g.reg(t.columns[c].ty));
        }
    }
    let mut regs = Regs::default();
    g.hoist = true;
    for e in keyed.iter().flatten().chain(&rest) {
        g.hoist(e);
    }
    for (_, e) in items {
        g.hoist(e);
    }
    let c = g.cursor(&t.name, Mode::Read);
    g.op(Op::Begin, [READ, 0, 0]);
    g.op(Op::Open, [c, 0, 0]);
    // Jumps to the end (a missed seek, or no rows) and to the next row.
    let mut to_end: Vec<usize> = Vec::new();
    let mut to_next: Vec<usize> = Vec::new();
    // Where `next` jumps back to; a seek has no loop.
    let mut top = 0;
    if seek {
        let parts: Vec<TExpr> = keyed.into_iter().flatten().collect();
        let regs: Vec<u32> = parts.iter().map(|e| g.value(e)).collect();
        // A key part that may be NULL: `id = NULL` is never true, but a
        // key with a NULL in it can exist (spec 3.2.1), so skip the seek.
        for (e, &r) in parts.iter().zip(&regs) {
            if !matches!(e, TExpr::Const(v, _) if *v != Value::Null) {
                to_end.push(g.op(Op::JumpIfNull, [r, 0, 0]));
            }
        }
        // Key parts already in consecutive registers (constants hoisted
        // in key order) need no moves.
        let consecutive = regs
            .iter()
            .enumerate()
            .all(|(i, &r)| r == regs[0] + i as u32);
        let first = if consecutive {
            regs[0]
        } else {
            let tys: Vec<Type> = parts.iter().map(TExpr::ty).collect();
            let first = g.regs(&tys, false);
            for (i, &r) in regs.iter().enumerate() {
                g.op(Op::Move, [first + i as u32, r, 0]);
            }
            first
        };
        let k = g.reg(Type::Bytes);
        g.op(Op::MakeKey, [k, first, regs.len() as u32]);
        to_end.push(g.op(Op::SeekEq, [c, k, 0]));
    } else {
        to_end.push(g.op(Op::First, [c, 0, 0]));
        top = g.here();
    }
    // Columns the test reads, the test, then the other columns: a row
    // the test drops costs only what the test needed.
    load(g, t, c, &first_phase, &mut regs);
    for e in &rest {
        let test = *regs.test.get_or_insert_with(|| g.reg(Type::Bool));
        g.compute(e, test);
        to_next.push(g.op(Op::JumpIfNot, [test, 0, 0]));
    }
    load(g, t, c, &used, &mut regs);
    for (i, (_, e)) in items.iter().enumerate() {
        let dst = out + i as u32;
        if g.home.get(column_of(e)).copied().flatten() != Some(dst) {
            g.compute(e, dst);
        }
    }
    g.op(Op::Emit, [out, items.len() as u32, 0]);
    if seek {
        let end = g.here();
        for j in to_next {
            g.patch(j, 1, end);
        }
    } else {
        let next = g.op(Op::Next, [c, top, 0]);
        for j in to_next {
            g.patch(j, 1, next as u32);
        }
    }
    let end = g.op(Op::Halt, [0, 0, 0]) as u32;
    for j in to_end {
        let slot = match g.p.code[j].op {
            Op::SeekEq => 2,
            _ => 1,
        };
        g.patch(j, slot, end);
    }
    Ok(())
}

/// The column a bare column item reads, or an index past every column.
fn column_of(e: &TExpr) -> usize {
    match e {
        TExpr::Column(c, _) => *c,
        _ => usize::MAX,
    }
}

/// `keycol = value` (either way round), where the value reads no column
/// and has the column's type: part `k` of a key to seek.
fn key_part(e: &TExpr, t: &Table) -> Option<(usize, TExpr)> {
    let TExpr::Binary(Op::Eq, a, b, _) = e else {
        return None;
    };
    for (x, y) in [(a, b), (b, a)] {
        if let TExpr::Column(c, ty) = **x {
            let mut cols = Vec::new();
            y.columns(&mut cols);
            if let Some(k) = t.key.iter().position(|&k| k == c)
                && cols.is_empty()
                && y.ty() == ty
            {
                return Some((k, (**y).clone()));
            }
        }
    }
    None
}

/// Registers a scan makes when it first needs them: the row's key, its
/// value, and the result of a test.
#[derive(Default)]
struct Regs {
    key: Option<u32>,
    value: Option<u32>,
    test: Option<u32>,
}

/// Reads the columns in `cols` not read yet: `key` or `value` once per
/// row, then one `key_column` or `column` per column.
fn load(g: &mut Gen, t: &Table, c: u32, cols: &[usize], r: &mut Regs) {
    for &col in cols {
        let Some(home) = g.home[col] else { continue };
        let done = g.p.code.iter().any(|i| {
            matches!(i.op, Op::Column | Op::KeyColumn) && i.a[0] == home
        });
        if done {
            continue;
        }
        match t.place(col) {
            Place::Key(n) => {
                let k = match r.key {
                    Some(k) => k,
                    None => {
                        let k = g.reg(Type::Bytes);
                        g.op(Op::Key, [k, c, 0]);
                        *r.key.insert(k)
                    }
                };
                g.op(Op::KeyColumn, [home, k, n]);
            }
            Place::Value(n) => {
                let v = match r.value {
                    Some(v) => v,
                    None => {
                        let v = g.reg(Type::Bytes);
                        g.op(Op::Value, [v, c, 0]);
                        *r.value.insert(v)
                    }
                };
                g.op(Op::Column, [home, v, n]);
            }
        }
    }
}
