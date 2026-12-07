//! SELECT, from the bound query to the program (chapters 13 and 14).
//!
//! A query is a pipeline, and the program is written stage by stage:
//!
//! 1. **Access**: how the rows are found. A walk over the whole table;
//!    one seek, when WHERE fixes the whole primary key; or (chapter 14) a
//!    range of keys that share a prefix, of the primary key or of an
//!    index, when WHERE fixes its first columns with `=`.
//! 2. **Filter**: the rest of WHERE, tested on each row.
//! 3. **Group** (chapter 14): rows into a sorter keyed by their GROUP BY
//!    values, then one pass over the sorted rows that keeps a running
//!    count, sum, minimum or maximum per group.
//! 4. **Order** (chapter 14): output rows into a sorter keyed by their
//!    ORDER BY values, then one pass over it in order.
//! 5. **Output**: OFFSET skips rows, LIMIT stops the run early, and each
//!    row goes to its sink: `emit` for a query, a write for INSERT ...
//!    SELECT.
//!
//! The rules that choose an access are fixed (the longest prefix wins);
//! chapter 15 replaces them with a planner that compares costs.

use crate::bind::{AggDef, AggFn, Binder, Scope, TExpr, has_agg};
use crate::codegen::{Gen, READ};
use crate::index::Index;
use crate::table::{Place, Table};
use crate::{Catalog, SqlError, ast, conjuncts, result_name, schema};
use platodb_format::Value;
use platodb_format::key::Dir;
use platodb_vm::op::Op;
use platodb_vm::program::{Mode, Type};

/// A table and its indexes, as the catalog describes them.
#[derive(Debug, Clone)]
pub struct Schema {
    pub table: Table,
    pub indexes: Vec<Index>,
}

/// How the rows are found (stage 1).
#[derive(Debug, Clone)]
pub enum Access {
    /// Every row, in key order.
    Full,
    /// The one row whose key is these values, in key order.
    Seek(Vec<TExpr>),
    /// The rows whose first key columns (of the table, None, or of index
    /// `i`) are these values.
    Prefix(Option<usize>, Vec<TExpr>),
}

/// `col = value` (either way round), where the value reads no column
/// and has the column's type.
fn col_eq(e: &TExpr) -> Option<(usize, TExpr)> {
    let TExpr::Binary(Op::Eq, a, b, _) = e else {
        return None;
    };
    for (x, y) in [(a, b), (b, a)] {
        if let TExpr::Column(c, ty) = **x {
            let mut cols = Vec::new();
            y.columns(&mut cols);
            if cols.is_empty() && y.ty() == ty {
                return Some((c, (**y).clone()));
            }
        }
    }
    None
}

/// Stage 1's rules: the whole primary key fixed by `=` is a seek;
/// otherwise the longest prefix of the primary key or of an index fixed
/// by `=` (on a tie: the primary key, then an index that covers `need`,
/// the columns the statement reads, then the first index by name);
/// otherwise the whole table. Returns the access and the tests it leaves
/// for each row. A float column never starts a prefix: `=` on floats is
/// not equality of keys (-0.0 = 0.0).
pub fn choose(
    s: &Schema,
    filter: Vec<TExpr>,
    need: &[usize],
) -> (Access, Vec<TExpr>) {
    let t = &s.table;
    let eqs: Vec<Option<(usize, TExpr)>> = filter.iter().map(col_eq).collect();
    // The first `=` of each key column.
    let mut keyed: Vec<Option<usize>> = vec![None; t.key.len()];
    for (i, e) in eqs.iter().enumerate() {
        if let Some((c, _)) = e
            && let Some(k) = t.key.iter().position(|x| x == c)
            && keyed[k].is_none()
        {
            keyed[k] = Some(i);
        }
    }
    let take =
        |used: &[usize], filter: Vec<TExpr>| -> (Vec<TExpr>, Vec<TExpr>) {
            let parts = used
                .iter()
                .map(|&i| eqs[i].as_ref().expect("an equality").1.clone())
                .collect();
            let rest = filter
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !used.contains(i))
                .map(|(_, e)| e)
                .collect();
            (parts, rest)
        };
    if keyed.iter().all(Option::is_some) {
        let used: Vec<usize> = keyed.iter().flatten().copied().collect();
        let (parts, rest) = take(&used, filter);
        return (Access::Seek(parts), rest);
    }
    let first_eq = |c: usize| {
        eqs.iter().position(|e| {
            e.as_ref().is_some_and(|(x, _)| *x == c)
                && t.columns[c].ty != Type::Float
        })
    };
    let prefix = |cols: &mut dyn Iterator<Item = usize>| {
        let mut used = Vec::new();
        for c in cols {
            match first_eq(c) {
                Some(i) => used.push(i),
                None => break,
            }
        }
        used
    };
    let mut best: (Option<usize>, Vec<usize>) =
        (None, prefix(&mut t.key.iter().copied()));
    let mut order: Vec<usize> = (0..s.indexes.len()).collect();
    order.sort_by_key(|&i| (!covers(s, i, need), s.indexes[i].name.clone()));
    for i in order {
        let used = prefix(&mut s.indexes[i].columns.iter().map(|c| c.0));
        if used.len() > best.1.len() {
            best = (Some(i), used);
        }
    }
    if !best.1.is_empty() {
        let (parts, rest) = take(&best.1, filter);
        return (Access::Prefix(best.0, parts), rest);
    }
    // The whole table: chapter 13's order of the tests, with the key
    // columns' tests first, as it wrote them.
    let mut rest = Vec::new();
    let mut parts: Vec<Option<TExpr>> = vec![None; t.key.len()];
    for (i, e) in filter.into_iter().enumerate() {
        match keyed.iter().position(|k| *k == Some(i)) {
            Some(k) => parts[k] = eqs[i].clone().map(|x| x.1),
            None => rest.push(e),
        }
    }
    for (k, v) in parts.into_iter().enumerate() {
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
    (Access::Full, rest)
}

/// Registers a scan makes when it first needs them: the row's key, its
/// value, and the result of a test.
#[derive(Default)]
pub struct Regs {
    pub key: Option<u32>,
    pub value: Option<u32>,
    pub test: Option<u32>,
}

/// A scan being written: where its loop starts and the jumps that wait
/// for the next row or the end.
pub struct Scan {
    /// The table's cursor, on the row once the access has found it.
    pub tc: u32,
    /// The cursor whose `next` moves to the next row: the table's or
    /// the index's; None for a seek, which finds one row at most.
    pub step: Option<u32>,
    pub top: u32,
    pub to_next: Vec<usize>,
    pub to_end: Vec<usize>,
    pub regs: Regs,
    /// Reading the columns from the index's key alone (a covering
    /// index): its key register and the index.
    pub covering: Option<(u32, usize)>,
}

/// Declares the scan's cursors; `write` makes the table's (and an
/// index's) a write cursor, for UPDATE and DELETE. Returns the table
/// cursor and the index cursor, if the access uses an index.
pub fn cursors(
    g: &mut Gen,
    s: &Schema,
    access: &Access,
    mode: Mode,
) -> (u32, Option<u32>) {
    let tc = g.cursor(&s.table.name, mode);
    let ic = match access {
        Access::Prefix(Some(i), _) => Some(g.cursor(&s.indexes[*i].name, mode)),
        _ => None,
    };
    (tc, ic)
}

/// Can the index give every column in `cols` from its key alone?
pub fn covers(s: &Schema, i: usize, cols: &[usize]) -> bool {
    let ix = &s.indexes[i];
    cols.iter()
        .all(|&c| ix.reads(c) || (!ix.unique && s.table.key.contains(&c)))
}

/// Stage 1, written after `begin` and the cursors' `open`: positions
/// the cursor on the first row, or jumps to the end. `need` is every
/// column the rest of the program reads, for the covering test.
pub fn start(
    g: &mut Gen,
    s: &Schema,
    access: &Access,
    tc: u32,
    ic: Option<u32>,
    need: &[usize],
) -> Scan {
    let mut sc = Scan {
        tc,
        step: None,
        top: 0,
        to_next: Vec::new(),
        to_end: Vec::new(),
        regs: Regs::default(),
        covering: None,
    };
    match access {
        Access::Full => {
            sc.to_end.push(g.op(Op::First, [tc, 0, 0]));
            sc.top = g.here();
            sc.step = Some(tc);
        }
        Access::Seek(parts) => {
            let k = key_of(g, parts, &vec![Dir::Asc; parts.len()], &mut sc);
            sc.to_end.push(g.op(Op::SeekEq, [tc, k, 0]));
        }
        Access::Prefix(which, parts) => {
            let dirs: Vec<Dir> = match which {
                None => vec![Dir::Asc; parts.len()],
                Some(i) => s.indexes[*i].columns[..parts.len()]
                    .iter()
                    .map(|c| c.1)
                    .collect(),
            };
            let pfx = key_of(g, parts, &dirs, &mut sc);
            let c = ic.unwrap_or(tc);
            sc.to_end.push(g.op(Op::SeekGe, [c, pfx, 0]));
            sc.top = g.here();
            sc.step = Some(c);
            // Still under the prefix? Every key that starts with the
            // prefix's bytes has those first columns (spec 3.2.6).
            let k = g.reg(Type::Bytes);
            g.op(Op::Key, [k, c, 0]);
            let under = g.reg(Type::Bool);
            g.op(Op::StartsWith, [under, k, pfx]);
            sc.to_end.push(g.op(Op::JumpIfNot, [under, 0, 0]));
            match which {
                None => sc.regs.key = Some(k),
                Some(i) if covers(s, *i, need) => sc.covering = Some((k, *i)),
                Some(_) => {
                    // The row the index entry names: the intrinsic.
                    let j = g.op(Op::IndexSeek, [tc, c, 0]);
                    sc.to_next.push(j);
                }
            }
        }
    }
    sc
}

/// The key of `parts` with these directions, in a new register; a part
/// that may be NULL ends the scan (`col = NULL` is never true).
fn key_of(g: &mut Gen, parts: &[TExpr], dirs: &[Dir], sc: &mut Scan) -> u32 {
    let regs: Vec<u32> = parts.iter().map(|e| g.value(e)).collect();
    for (e, &r) in parts.iter().zip(&regs) {
        if !matches!(e, TExpr::Const(v, _) if *v != Value::Null) {
            sc.to_end.push(g.op(Op::JumpIfNull, [r, 0, 0]));
        }
    }
    let tys: Vec<Type> = parts.iter().map(TExpr::ty).collect();
    make_key(g, &regs, &tys, dirs)
}

/// A key from values in any registers, each part ascending or
/// descending, in a new register.
pub fn make_key(g: &mut Gen, regs: &[u32], tys: &[Type], dirs: &[Dir]) -> u32 {
    let dst = g.reg(Type::Bytes);
    make_key_into(g, dst, regs, tys, dirs);
    dst
}

/// The key into `dst`: `make_key` over consecutive registers (moved
/// there if they are not), one per run of parts with the same
/// direction, the descending runs inverted (`desc_key`), joined with
/// `concat`. All ascending, the usual case, is one `make_key`.
pub fn make_key_into(
    g: &mut Gen,
    dst: u32,
    regs: &[u32],
    tys: &[Type],
    dirs: &[Dir],
) {
    let consecutive = regs
        .iter()
        .enumerate()
        .all(|(i, &r)| r == regs[0] + i as u32);
    let first = if consecutive {
        regs[0]
    } else {
        let first = g.regs(tys, false);
        for (i, &r) in regs.iter().enumerate() {
            g.op(Op::Move, [first + i as u32, r, 0]);
        }
        first
    };
    let mut i = 0;
    while i < regs.len() {
        let mut j = i + 1;
        while j < regs.len() && dirs[j] == dirs[i] {
            j += 1;
        }
        let k = if i == 0 { dst } else { g.reg(Type::Bytes) };
        g.op(Op::MakeKey, [k, first + i as u32, (j - i) as u32]);
        if dirs[i] == Dir::Desc {
            g.op(Op::DescKey, [k, k, 0]);
        }
        if i > 0 {
            g.op(Op::Concat, [dst, dst, k]);
        }
        i = j;
    }
}

/// Reads the columns in `cols` not read yet, from the table's row or,
/// for a covering index, from the index's key.
pub fn load(g: &mut Gen, s: &Schema, sc: &mut Scan, cols: &[usize]) {
    let t = &s.table;
    for &col in cols {
        let Some(home) = g.home[col] else { continue };
        let done = g.p.code.iter().any(|i| {
            matches!(i.op, Op::Column | Op::KeyColumn) && i.a[0] == home
        });
        if done {
            continue;
        }
        if let Some((k, i)) = sc.covering {
            let ix = &s.indexes[i];
            let n = match ix.columns.iter().position(|c| c.0 == col) {
                Some(n) => n,
                None => {
                    let pk = t.key.iter().position(|&x| x == col);
                    ix.columns.len() + pk.expect("a covered column")
                }
            };
            g.op(Op::KeyColumn, [home, k, n as u32]);
            continue;
        }
        let c = sc.tc;
        match t.place(col) {
            Place::Key(n) => {
                let k = match sc.regs.key {
                    Some(k) => k,
                    None => {
                        let k = g.reg(Type::Bytes);
                        g.op(Op::Key, [k, c, 0]);
                        *sc.regs.key.insert(k)
                    }
                };
                g.op(Op::KeyColumn, [home, k, n]);
            }
            Place::Value(n) => {
                let v = match sc.regs.value {
                    Some(v) => v,
                    None => {
                        let v = g.reg(Type::Bytes);
                        g.op(Op::Value, [v, c, 0]);
                        *sc.regs.value.insert(v)
                    }
                };
                g.op(Op::Column, [home, v, n]);
            }
        }
    }
}

/// The tests of stage 2: each jumps to the next row when not true.
pub fn tests(g: &mut Gen, sc: &mut Scan, rest: &[TExpr]) {
    for e in rest {
        let test = *sc.regs.test.get_or_insert_with(|| g.reg(Type::Bool));
        g.compute(e, test);
        sc.to_next.push(g.op(Op::JumpIfNot, [test, 0, 0]));
    }
}

/// The end of the loop: `next` (none for a seek), and every jump that
/// waited for it or for the end. Returns where the end is: the
/// instruction after the loop.
pub fn finish(g: &mut Gen, sc: Scan) -> u32 {
    let next = match sc.step {
        Some(c) => g.op(Op::Next, [c, sc.top, 0]) as u32,
        None => g.here(),
    };
    for j in sc.to_next {
        g.patch_label(j, next);
    }
    let end = g.here();
    for j in sc.to_end {
        g.patch_label(j, end);
    }
    end
}

/// One ORDER BY term, bound: an output column or an expression.
#[derive(Debug, Clone)]
pub enum SortKey {
    Item(usize),
    Expr(TExpr),
}

/// A SELECT with every name resolved and every type known.
pub struct Bound {
    pub schema: Option<Schema>,
    pub items: Vec<(String, TExpr)>,
    pub filter: Vec<TExpr>,
    pub groups: Vec<TExpr>,
    pub aggs: Vec<AggDef>,
    pub grouped: bool,
    pub having: Option<TExpr>,
    /// Key, descending, NULLs first.
    pub order: Vec<(SortKey, bool, bool)>,
    pub limit: Option<TExpr>,
    pub offset: Option<TExpr>,
    pub params: Vec<Option<Type>>,
}

fn err(code: &'static str, msg: impl Into<String>, at: ast::Pos) -> SqlError {
    SqlError::new(code, msg, at.0)
}

/// Binds a SELECT. `params` are the parameter types known so far (an
/// INSERT ... SELECT shares them).
pub fn bind(
    s: &ast::Select,
    cat: &mut Catalog<'_>,
    params: Vec<Option<Type>>,
) -> Result<Bound, SqlError> {
    let sch = match &s.from {
        Some(f) => Some(schema(&f.name, cat)?),
        None => None,
    };
    let called = s
        .from
        .as_ref()
        .map(|f| f.alias.as_ref().unwrap_or(&f.name).name.clone());
    let t = sch.as_ref().map(|s| &s.table);
    let mut b = Binder::new(Scope {
        table: t.zip(called),
    });
    b.params = params;
    // WHERE first: aggregates are not allowed there.
    b.aggs = Err("WHERE");
    let filter = match &s.filter {
        Some(w) => {
            let e = b.bind(w, Some(Type::Bool))?;
            if e.ty() != Type::Bool {
                return Err(err(
                    "42804",
                    format!(
                        "argument of WHERE must be type bool, not type {}",
                        e.ty().name()
                    ),
                    w.pos,
                ));
            }
            let mut c = Vec::new();
            conjuncts(e, &mut c);
            c
        }
        None => Vec::new(),
    };
    b.aggs = Err("GROUP BY");
    let mut groups = Vec::new();
    for g in &s.group {
        groups.push(b.bind(g, None)?);
    }
    let grouped = !s.group.is_empty()
        || s.having.is_some()
        || s.items.iter().any(|i| match i {
            ast::Item::Expr { expr, .. } => has_agg(expr),
            _ => false,
        });
    b.aggs = Ok(Vec::new());
    let mut items: Vec<(String, TExpr, ast::Pos)> = Vec::new();
    for it in &s.items {
        match it {
            ast::Item::Star(at) => {
                let Some(t) = t else {
                    return Err(err(
                        "42601",
                        "SELECT * with no tables specified is not valid",
                        *at,
                    ));
                };
                for (i, c) in t.columns.iter().enumerate() {
                    items.push((c.name.clone(), TExpr::Column(i, c.ty), *at));
                }
            }
            ast::Item::Expr { expr, alias } => {
                // An item with no type of its own (`SELECT $1`, `SELECT
                // NULL`) is text, as PostgreSQL resolves it.
                let want = match b.natural(expr)? {
                    None => Some(Type::Text),
                    Some(_) => None,
                };
                let name = alias
                    .as_ref()
                    .map_or_else(|| result_name(expr), |a| a.name.clone());
                items.push((name, b.bind(expr, want)?, expr.pos));
            }
        }
    }
    let having = match &s.having {
        Some(h) => {
            let e = b.bind(h, Some(Type::Bool))?;
            if e.ty() != Type::Bool {
                return Err(err(
                    "42804",
                    format!(
                        "argument of HAVING must be type bool, not type {}",
                        e.ty().name()
                    ),
                    h.pos,
                ));
            }
            Some((e, h.pos))
        }
        None => None,
    };
    let mut order = Vec::new();
    for o in &s.order {
        let key = match &o.expr.kind {
            ast::Kind::Int(n) => {
                if *n < 1 || *n as usize > items.len() {
                    return Err(err(
                        "42P10",
                        format!("ORDER BY position {n} is not in select list"),
                        o.expr.pos,
                    ));
                }
                SortKey::Item(*n as usize - 1)
            }
            ast::Kind::Column(None, c)
                if items.iter().any(|i| i.0 == c.name) =>
            {
                let n = items.iter().filter(|i| i.0 == c.name).count();
                if n > 1 {
                    return Err(err(
                        "42702",
                        format!("ORDER BY \"{}\" is ambiguous", c.name),
                        o.expr.pos,
                    ));
                }
                SortKey::Item(items.iter().position(|i| i.0 == c.name).unwrap())
            }
            _ => SortKey::Expr(b.bind(&o.expr, None)?),
        };
        order.push((key, o.desc, o.nulls_first.unwrap_or(o.desc), o.expr.pos));
    }
    let aggs = std::mem::replace(&mut b.aggs, Err("LIMIT")).unwrap_or_default();
    let mut count =
        |e: &Option<ast::Expr>, what: &str| -> Result<_, SqlError> {
            let Some(e) = e else { return Ok(None) };
            let x = b.bind(e, Some(Type::Int))?;
            if x.ty() != Type::Int {
                return Err(err(
                    "42804",
                    format!(
                        "argument of {what} must be type int, not type {}",
                        x.ty().name()
                    ),
                    e.pos,
                ));
            }
            Ok(Some(x))
        };
    let limit = count(&s.limit, "LIMIT")?;
    let offset = count(&s.offset, "OFFSET")?;
    // A grouped query sees each group, not each row: what it computes
    // must be a GROUP BY expression, an aggregate, or made of those.
    let mut items: Vec<(String, TExpr)> = items
        .into_iter()
        .map(|(n, e, at)| {
            if grouped {
                let e = e.grouped(&groups);
                ungrouped(&e, t, at)?;
                Ok((n, e))
            } else {
                Ok((n, e))
            }
        })
        .collect::<Result<_, SqlError>>()?;
    let having = match having {
        Some((e, at)) => {
            let e = e.grouped(&groups);
            ungrouped(&e, t, at)?;
            Some(e)
        }
        None => None,
    };
    let order = order
        .into_iter()
        .map(|(k, d, n, at)| {
            let k = match k {
                SortKey::Expr(e) if grouped => {
                    let e = e.grouped(&groups);
                    ungrouped(&e, t, at)?;
                    SortKey::Expr(e)
                }
                k => k,
            };
            Ok((k, d, n))
        })
        .collect::<Result<_, SqlError>>()?;
    if grouped && sch.is_none() {
        return Err(err(
            "0A000",
            "aggregates need a FROM clause in platodb",
            s.items.first().map_or(ast::Pos(0), |i| match i {
                ast::Item::Star(p) => *p,
                ast::Item::Expr { expr, .. } => expr.pos,
            }),
        ));
    }
    items.shrink_to_fit();
    Ok(Bound {
        schema: sch.clone(),
        items,
        filter,
        groups,
        aggs,
        grouped,
        having,
        order,
        limit,
        offset,
        params: b.params,
    })
}

/// PostgreSQL's 42803: a column a grouped query reads outside both its
/// GROUP BY expressions and its aggregates.
fn ungrouped(
    e: &TExpr,
    t: Option<&Table>,
    at: ast::Pos,
) -> Result<(), SqlError> {
    let mut cols = Vec::new();
    e.columns(&mut cols);
    match (cols.first(), t) {
        (Some(&c), Some(t)) => Err(err(
            "42803",
            format!(
                "column \"{}.{}\" must appear in the GROUP BY clause or be \
                 used in an aggregate function",
                t.name, t.columns[c].name
            ),
            at,
        )),
        _ => Ok(()),
    }
}

/// Where each row a query makes goes: `emit` for a SELECT.
pub type Sink<'a> = dyn FnMut(&mut Gen, u32) + 'a;

/// Writes the program of a bound query. `mode` is the transaction's;
/// `setup` runs after `begin` (INSERT ... SELECT opens its cursors
/// there); `sink` writes what is done with each output row, whose
/// values are in consecutive registers from the one it is given.
/// `materialize` reads every row before the first goes to the sink: an
/// INSERT ... SELECT on one table must not read its own rows.
pub fn generate(
    g: &mut Gen,
    q: &Bound,
    mode: u32,
    materialize: bool,
    setup: &mut dyn FnMut(&mut Gen),
    sink: &mut Sink<'_>,
) {
    let out_types: Vec<Type> = q.items.iter().map(|i| i.1.ty()).collect();
    let out = g.regs(&out_types, false);
    let n = q.items.len() as u32;
    let Some(s) = &q.schema else {
        // No table: no transaction for a query, no loop, one row.
        if mode != READ {
            g.op(Op::Begin, [mode, 0, 0]);
            setup(g);
        }
        for (i, (_, e)) in q.items.iter().enumerate() {
            g.compute(e, out + i as u32);
        }
        let mut lim = Limit::new(g, q);
        lim.output(g, out, sink);
        let end = g.op(Op::Halt, [0, 0, 0]) as u32;
        lim.patch(g, end);
        return;
    };
    let t = &s.table;
    let sorted = !q.order.is_empty() || materialize;
    let direct = !q.grouped && !sorted;
    let mut need = Vec::new();
    for e in q
        .filter
        .iter()
        .chain(&q.groups)
        .chain(q.items.iter().map(|i| &i.1))
    {
        e.columns(&mut need);
    }
    for a in q.aggs.iter().filter_map(|a| a.arg.as_ref()) {
        a.columns(&mut need);
    }
    for (k, ..) in &q.order {
        if let SortKey::Expr(e) = k {
            e.columns(&mut need);
        }
    }
    let (access, rest) = choose(s, q.filter.clone(), &need);
    g.home = vec![None; t.columns.len()];
    // An item that is a bare column is loaded straight into its place in
    // the output row.
    if !q.grouped {
        for (i, (_, e)) in q.items.iter().enumerate() {
            if let TExpr::Column(c, _) = e
                && g.home[*c].is_none()
            {
                g.home[*c] = Some(out + i as u32);
            }
        }
    }
    // The columns the tests read, then all the columns the rows need.
    let mut used = Vec::new();
    for c in &rest {
        c.columns(&mut used);
    }
    let first_phase = used.clone();
    let mut per_row: Vec<&TExpr> = Vec::new();
    if q.grouped {
        per_row.extend(&q.groups);
        per_row.extend(q.aggs.iter().filter_map(|a| a.arg.as_ref()));
    } else {
        per_row.extend(q.items.iter().map(|i| &i.1));
        for (k, ..) in &q.order {
            if let SortKey::Expr(e) = k {
                per_row.push(e);
            }
        }
    }
    for e in &per_row {
        e.columns(&mut used);
    }
    for &c in &used {
        if g.home[c].is_none() {
            g.home[c] = Some(g.reg(t.columns[c].ty));
        }
    }
    g.hoist = true;
    let parts: &[TExpr] = match &access {
        Access::Seek(p) | Access::Prefix(_, p) => p,
        Access::Full => &[],
    };
    for e in parts.iter().chain(&rest) {
        g.hoist(e);
    }
    for e in &per_row {
        g.hoist(e);
    }
    // What is computed once per group, or once: constants too.
    if q.grouped {
        for e in q.items.iter().map(|i| &i.1).chain(&q.having) {
            g.hoist(e);
        }
        for (k, ..) in &q.order {
            if let SortKey::Expr(e) = k {
                g.hoist(e);
            }
        }
    }
    for e in q.limit.iter().chain(&q.offset) {
        g.hoist(e);
    }
    // Read cursors, also in the write transaction of an INSERT ...
    // SELECT: the query only reads.
    let (tc, ic) = cursors(g, s, &access, Mode::Read);
    g.op(Op::Begin, [mode, 0, 0]);
    g.op(Op::Open, [tc, 0, 0]);
    if let Some(ic) = ic {
        g.op(Op::Open, [ic, 0, 0]);
    }
    setup(g);
    let cg = (q.grouped && !q.groups.is_empty()).then(|| g.sorter());
    let cs = sorted.then(|| g.sorter());
    for c in cg.iter().chain(cs.iter()) {
        g.op(Op::Open, [*c, 0, 0]);
    }
    let mut lim = Limit::new(g, q);
    let agg = Aggs::new(g, q);
    if q.grouped && q.groups.is_empty() {
        agg.reset(g);
    }
    // The row number, for a materialized query with no ORDER BY.
    let rowno = (materialize && q.order.is_empty()).then(|| {
        let r = g.reg(Type::Int);
        let z = g.konst(Value::Int(0));
        g.op(Op::Load, [r, z, 0]);
        r
    });
    let mut sc = start(g, s, &access, tc, ic, &used);
    load(g, s, &mut sc, &first_phase);
    tests(g, &mut sc, &rest);
    load(g, s, &mut sc, &used);
    if direct {
        for (i, (_, e)) in q.items.iter().enumerate() {
            let dst = out + i as u32;
            if g.home.get(column_of(e)).copied().flatten() != Some(dst) {
                g.compute(e, dst);
            }
        }
        lim.output(g, out, sink);
    } else if !q.grouped {
        let cs = cs.expect("a sorter");
        for (i, (_, e)) in q.items.iter().enumerate() {
            let dst = out + i as u32;
            if g.home.get(column_of(e)).copied().flatten() != Some(dst) {
                g.compute(e, dst);
            }
        }
        sort_put(g, q, cs, out, rowno);
    } else if let Some(cg) = cg {
        // Stage 3: the group's values and the aggregates' arguments
        // into the sorter, keyed by the group's values.
        let vals: Vec<&TExpr> = q
            .groups
            .iter()
            .chain(q.aggs.iter().filter_map(|a| a.arg.as_ref()))
            .collect();
        let tys: Vec<Type> = vals.iter().map(|e| e.ty()).collect();
        let first = g.regs(&tys, false);
        for (i, e) in vals.iter().enumerate() {
            g.compute(e, first + i as u32);
        }
        let k = g.reg(Type::Bytes);
        g.op(Op::MakeKey, [k, first, q.groups.len() as u32]);
        let v = g.reg(Type::Bytes);
        g.op(Op::MakeRow, [v, first, vals.len() as u32]);
        g.op(Op::Put, [cg, k, v]);
    } else {
        let args: Vec<Option<u32>> = q
            .aggs
            .iter()
            .map(|a| a.arg.as_ref().map(|e| g.value(e)))
            .collect();
        agg.step(g, &args);
    }
    finish(g, sc);
    if q.grouped {
        let finish_group =
            |g: &mut Gen, agg: &Aggs, lim: &mut Limit, sink: &mut Sink<'_>| {
                agg.done(g, q);
                let mut skip = None;
                if let Some(h) = &q.having {
                    let t = g.reg(Type::Bool);
                    g.compute(h, t);
                    skip = Some(g.op(Op::JumpIfNot, [t, 0, 0]));
                }
                for (i, (_, e)) in q.items.iter().enumerate() {
                    g.compute(e, out + i as u32);
                }
                match cs {
                    Some(cs) => sort_put(g, q, cs, out, None),
                    None => lim.output(g, out, sink),
                }
                if let Some(j) = skip {
                    let here = g.here();
                    g.patch_label(j, here);
                }
            };
        match cg {
            None => finish_group(g, &agg, &mut lim, sink),
            Some(cg) => {
                // One pass over the rows in group order: a new key
                // ends the group before it.
                let prev = g.reg(Type::Bytes);
                let gtys: Vec<Type> = q.groups.iter().map(TExpr::ty).collect();
                let g0 = g.regs(&gtys, false);
                g.groups = (0..q.groups.len() as u32).map(|i| g0 + i).collect();
                let empty = g.op(Op::First, [cg, 0, 0]);
                let top = g.here();
                let k = g.reg(Type::Bytes);
                g.op(Op::Key, [k, cg, 0]);
                let v = g.reg(Type::Bytes);
                g.op(Op::Value, [v, cg, 0]);
                let d = g.reg(Type::Bool);
                g.op(Op::IsDistinct, [d, k, prev]);
                let same = g.op(Op::JumpIfNot, [d, 0, 0]);
                let first = g.op(Op::JumpIfNull, [prev, 0, 0]);
                finish_group(g, &agg, &mut lim, sink);
                let here = g.here();
                g.patch_label(first, here);
                g.op(Op::Move, [prev, k, 0]);
                for i in 0..q.groups.len() as u32 {
                    g.op(Op::Column, [g0 + i, v, i]);
                }
                agg.reset(g);
                let here = g.here();
                g.patch_label(same, here);
                let mut col = q.groups.len() as u32;
                let mut args = Vec::new();
                for a in &q.aggs {
                    args.push(a.arg.as_ref().map(|e| {
                        let r = g.reg(e.ty());
                        g.op(Op::Column, [r, v, col]);
                        col += 1;
                        r
                    }));
                }
                agg.step(g, &args);
                g.op(Op::Next, [cg, top, 0]);
                let none = g.op(Op::JumpIfNull, [prev, 0, 0]);
                finish_group(g, &agg, &mut lim, sink);
                let end = g.here();
                g.patch_label(empty, end);
                g.patch_label(none, end);
            }
        }
    }
    if let Some(cs) = cs {
        // Stage 4: the output rows in order.
        let empty = g.op(Op::First, [cs, 0, 0]);
        let top = g.here();
        let v = g.reg(Type::Bytes);
        g.op(Op::Value, [v, cs, 0]);
        for i in 0..n {
            g.op(Op::Column, [out + i, v, i]);
        }
        lim.output(g, out, sink);
        g.op(Op::Next, [cs, top, 0]);
        let end = g.here();
        g.patch_label(empty, end);
    }
    let end = g.op(Op::Halt, [0, 0, 0]) as u32;
    lim.patch(g, end);
}

/// The column a bare column item reads, or an index past every column.
fn column_of(e: &TExpr) -> usize {
    match e {
        TExpr::Column(c, _) => *c,
        _ => usize::MAX,
    }
}

/// Stage 4's key: per ORDER BY term, a flag that puts NULLs first or
/// last, then the value; the terms with DESC inverted. Then the output
/// row goes into the sorter under it. Pairs with equal keys keep the
/// order they came in (the sorter is stable).
fn sort_put(g: &mut Gen, q: &Bound, cs: u32, out: u32, rowno: Option<u32>) {
    let mut regs = Vec::new();
    let mut tys = Vec::new();
    let mut dirs = Vec::new();
    if let Some(r) = rowno {
        let one = g.constant(Value::Int(1), Type::Int);
        g.op(Op::Add, [r, r, one]);
        regs.push(r);
        tys.push(Type::Int);
        dirs.push(Dir::Asc);
    }
    for (k, desc, nulls_first) in &q.order {
        let (v, ty) = match k {
            SortKey::Item(i) => (out + *i as u32, q.items[*i].1.ty()),
            SortKey::Expr(e) => (g.value(e), e.ty()),
        };
        // NULLs last ascending, first descending (PostgreSQL); the flag
        // is "is NULL" for that, "is not NULL" to turn it round.
        let pair = g.regs(&[Type::Bool, ty], false);
        let null = g.reg(ty);
        g.op(Op::IsDistinct, [pair, v, null]);
        if *nulls_first == *desc {
            g.op(Op::Not, [pair, pair, 0]);
        }
        g.op(Op::Move, [pair + 1, v, 0]);
        let d = if *desc { Dir::Desc } else { Dir::Asc };
        regs.extend([pair, pair + 1]);
        tys.extend([Type::Bool, ty]);
        dirs.extend([d, d]);
    }
    let k = make_key(g, &regs, &tys, &dirs);
    let row = g.reg(Type::Bytes);
    g.op(Op::MakeRow, [row, out, q.items.len() as u32]);
    g.op(Op::Put, [cs, k, row]);
}

/// LIMIT and OFFSET (stage 5): counters loaded once, before the scan.
struct Limit {
    limit: Option<u32>,
    offset: Option<u32>,
    zero: u32,
    one: u32,
    test: u32,
    /// Jumps to the end of the run: LIMIT reached.
    to_end: Vec<usize>,
}

impl Limit {
    fn new(g: &mut Gen, q: &Bound) -> Limit {
        if q.limit.is_none() && q.offset.is_none() {
            // Nothing to count: no registers, no instructions.
            return Limit {
                limit: None,
                offset: None,
                zero: 0,
                one: 0,
                test: 0,
                to_end: Vec::new(),
            };
        }
        let zero = g.constant(Value::Int(0), Type::Int);
        let one = g.constant(Value::Int(1), Type::Int);
        let test = g.reg(Type::Bool);
        let mut l = Limit {
            limit: None,
            offset: None,
            zero,
            one,
            test,
            to_end: Vec::new(),
        };
        if let Some(e) = &q.limit {
            let r = g.reg(Type::Int);
            g.compute(e, r);
            g.op(Op::Lt, [test, r, zero]);
            let j = g.op(Op::JumpIf, [test, 0, 0]);
            g.fail_from(j, "2201W", "LIMIT must not be negative".into());
            g.op(Op::Le, [test, r, zero]);
            l.to_end.push(g.op(Op::JumpIf, [test, 0, 0]));
            l.limit = Some(r);
        }
        if let Some(e) = &q.offset {
            let r = g.reg(Type::Int);
            g.compute(e, r);
            g.op(Op::Lt, [test, r, zero]);
            let j = g.op(Op::JumpIf, [test, 0, 0]);
            g.fail_from(j, "2201X", "OFFSET must not be negative".into());
            l.offset = Some(r);
        }
        l
    }

    /// One output row: skipped while OFFSET counts down, then to the
    /// sink; the end of the run once LIMIT rows went out.
    fn output(&mut self, g: &mut Gen, out: u32, sink: &mut Sink<'_>) {
        let mut skip = None;
        if let Some(o) = self.offset {
            g.op(Op::Gt, [self.test, o, self.zero]);
            let go = g.op(Op::JumpIfNot, [self.test, 0, 0]);
            g.op(Op::Sub, [o, o, self.one]);
            skip = Some(g.op(Op::Jump, [0, 0, 0]));
            let here = g.here();
            g.patch_label(go, here);
        }
        sink(g, out);
        if let Some(l) = self.limit {
            g.op(Op::Sub, [l, l, self.one]);
            g.op(Op::Le, [self.test, l, self.zero]);
            self.to_end.push(g.op(Op::JumpIf, [self.test, 0, 0]));
        }
        if let Some(j) = skip {
            let here = g.here();
            g.patch_label(j, here);
        }
    }

    fn patch(self, g: &mut Gen, end: u32) {
        for j in self.to_end {
            g.patch_label(j, end);
        }
    }
}

/// The running aggregates of one group (stage 3): one register each,
/// and for avg a count beside its sum.
struct Aggs {
    kinds: Vec<AggFn>,
    acc: Vec<u32>,
    count: Vec<Option<u32>>,
    /// What `TExpr::Agg` reads: `acc`, or for avg the quotient.
    result: Vec<u32>,
    zero: u32,
    one: u32,
    null: Vec<u32>,
    test: u32,
}

impl Aggs {
    fn new(g: &mut Gen, q: &Bound) -> Aggs {
        if q.aggs.is_empty() {
            return Aggs {
                kinds: Vec::new(),
                acc: Vec::new(),
                count: Vec::new(),
                result: Vec::new(),
                zero: 0,
                one: 0,
                null: Vec::new(),
                test: 0,
            };
        }
        let zero = g.constant(Value::Int(0), Type::Int);
        let one = g.constant(Value::Int(1), Type::Int);
        let test = g.reg(Type::Bool);
        let mut a = Aggs {
            kinds: Vec::new(),
            acc: Vec::new(),
            count: Vec::new(),
            result: Vec::new(),
            zero,
            one,
            null: Vec::new(),
            test,
        };
        for d in &q.aggs {
            let acc = g.reg(d.ty);
            a.kinds.push(d.f);
            a.acc.push(acc);
            // A register nothing writes: NULL for the whole run.
            a.null.push(g.reg(d.ty));
            let avg = d.f == AggFn::Avg;
            a.count.push(avg.then(|| g.reg(Type::Int)));
            a.result.push(if avg { g.reg(Type::Float) } else { acc });
        }
        g.aggs = a.result.clone();
        a
    }

    /// A new group: counts at 0, the others NULL (no value yet).
    fn reset(&self, g: &mut Gen) {
        for (i, &acc) in self.acc.iter().enumerate() {
            if let Some(c) = self.count[i] {
                g.op(Op::Move, [c, self.zero, 0]);
            }
            let from = match self.kinds[i] {
                AggFn::Count | AggFn::CountStar => self.zero,
                _ => self.null[i],
            };
            g.op(Op::Move, [acc, from, 0]);
        }
    }

    /// One row: each aggregate takes its argument, in `args`. A NULL
    /// argument is skipped, as SQL says; the first value starts a sum,
    /// a minimum or a maximum.
    fn step(&self, g: &mut Gen, args: &[Option<u32>]) {
        for (i, &acc) in self.acc.iter().enumerate() {
            let f = self.kinds[i];
            if f == AggFn::CountStar {
                g.op(Op::Add, [acc, acc, self.one]);
                continue;
            }
            let mut x = args[i].expect("an argument");
            let skip = g.op(Op::JumpIfNull, [x, 0, 0]);
            match f {
                AggFn::Count => {
                    g.op(Op::Add, [acc, acc, self.one]);
                }
                AggFn::Sum | AggFn::Avg => {
                    if let Some(c) = self.count[i] {
                        g.op(Op::Add, [c, c, self.one]);
                        if g.p.regs[x as usize].ty == Type::Int {
                            let xf = g.reg(Type::Float);
                            g.op(Op::Cast, [xf, x, 0]);
                            x = xf;
                        }
                    }
                    let init = g.op(Op::JumpIfNull, [acc, 0, 0]);
                    g.op(Op::Add, [acc, acc, x]);
                    let done = g.op(Op::Jump, [0, 0, 0]);
                    let here = g.here();
                    g.patch_label(init, here);
                    g.op(Op::Move, [acc, x, 0]);
                    let here = g.here();
                    g.patch_label(done, here);
                }
                _ => {
                    let set = g.op(Op::JumpIfNull, [acc, 0, 0]);
                    let cmp = if f == AggFn::Min { Op::Lt } else { Op::Gt };
                    g.op(cmp, [self.test, x, acc]);
                    let keep = g.op(Op::JumpIfNot, [self.test, 0, 0]);
                    let here = g.here();
                    g.patch_label(set, here);
                    g.op(Op::Move, [acc, x, 0]);
                    let here = g.here();
                    g.patch_label(keep, here);
                }
            }
            let here = g.here();
            g.patch_label(skip, here);
        }
    }

    /// The group's last row is in: avg divides its sum by its count
    /// (NULL when there were no values, since the sum is NULL).
    fn done(&self, g: &mut Gen, _q: &Bound) {
        for (i, &acc) in self.acc.iter().enumerate() {
            if let Some(c) = self.count[i] {
                let cf = g.reg(Type::Float);
                g.op(Op::Cast, [cf, c, 0]);
                g.op(Op::Div, [self.result[i], acc, cf]);
            }
        }
    }
}
