//! INSERT, UPDATE and DELETE (chapter 14), with the constraints they
//! check and the indexes they keep in step with the table.
//!
//! Every write to a row is a write to its table and to each index whose
//! entry for that row changes: an INSERT adds one entry per index, a
//! DELETE removes one, an UPDATE removes the old entry and adds the new
//! one, but only in the indexes whose columns it changes. All of it is
//! in the statement's one transaction, so a crash leaves the table and
//! its indexes as they were before the statement or after it, never
//! between (chapter 6's log does that, not this file).

use crate::bind::{Binder, Scope, TExpr, coerce};
use crate::codegen::{Gen, WRITE};
use crate::query::{self, Access, Scan, Schema};
use crate::table::{Place, Table};
use crate::{Catalog, SqlError, ast, conjuncts, param_types, schema};
use platodb_format::key::Dir;
use platodb_format::{Value, row};
use platodb_vm::op::Op;
use platodb_vm::program::{Mode, Program, Type};

fn err(code: &'static str, msg: impl Into<String>, at: ast::Pos) -> SqlError {
    SqlError::new(code, msg, at.0)
}

/// PostgreSQL's message for a NULL where NOT NULL forbids it.
pub fn not_null_msg(t: &Table, c: usize) -> String {
    format!(
        "null value in column \"{}\" of relation \"{}\" violates not-null \
         constraint",
        t.columns[c].name, t.name
    )
}

/// The key of index `i`'s entry for a row whose column `c` is in
/// register `col(c)`, written into a new register (spec 5.3): the
/// indexed columns, then the primary key's; for a UNIQUE index, the
/// primary key's only when an indexed column is NULL.
pub fn index_key(
    g: &mut Gen,
    s: &Schema,
    i: usize,
    col: &dyn Fn(usize) -> u32,
) -> u32 {
    let (t, ix) = (&s.table, &s.indexes[i]);
    // Chapter 16: a path's value, computed from the row's document.
    let term = |g: &mut Gen, c: usize| match t.virtual_of(c) {
        None => col(c),
        Some(v) => {
            let r = g.reg(v.ty);
            let j = crate::json::virtual_expr(v, v.doc);
            crate::json::emit(g, &j, col(v.doc), r);
            r
        }
    };
    let mut regs: Vec<u32> = Vec::new();
    for c in &ix.columns {
        regs.push(term(g, c.0));
    }
    let mut tys: Vec<Type> = ix.columns.iter().map(|c| t.ty(c.0)).collect();
    let mut dirs: Vec<Dir> = ix.columns.iter().map(|c| c.1).collect();
    let n = regs.len();
    for &k in &t.key {
        regs.push(col(k));
        tys.push(t.columns[k].ty);
        dirs.push(Dir::Asc);
    }
    let dst = g.reg(Type::Bytes);
    let nullable: Vec<u32> = ix
        .columns
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            t.virtual_of(c.0).is_some() || !t.columns[c.0].not_null
        })
        .map(|(j, _)| regs[j])
        .collect();
    if !ix.unique {
        query::make_key_into(g, dst, &regs, &tys, &dirs);
    } else if nullable.is_empty() {
        query::make_key_into(g, dst, &regs[..n], &tys[..n], &dirs[..n]);
    } else {
        let jumps: Vec<usize> = nullable
            .iter()
            .map(|&r| g.op(Op::JumpIfNull, [r, 0, 0]))
            .collect();
        query::make_key_into(g, dst, &regs[..n], &tys[..n], &dirs[..n]);
        let done = g.op(Op::Jump, [0, 0, 0]);
        let here = g.here();
        for j in jumps {
            g.patch_label(j, here);
        }
        query::make_key_into(g, dst, &regs, &tys, &dirs);
        let here = g.here();
        g.patch_label(done, here);
    }
    dst
}

/// A write cursor per index, in the order of the schema's indexes,
/// reusing `scan`'s cursor for the index the scan walks.
fn index_cursors(
    g: &mut Gen,
    s: &Schema,
    which: &[usize],
    scan: Option<(usize, u32)>,
) -> Vec<(usize, u32)> {
    which
        .iter()
        .map(|&i| match scan {
            Some((j, c)) if j == i => (i, c),
            _ => (i, g.cursor(&s.indexes[i].name, Mode::Write)),
        })
        .collect()
}

/// NOT NULL: a jump to a `fail` for each such column whose value may be
/// NULL (a constant that is not NULL needs no test).
fn check_not_null(
    g: &mut Gen,
    t: &Table,
    cols: &mut dyn Iterator<Item = (usize, Option<&TExpr>, u32)>,
) {
    for (c, e, r) in cols {
        // Chapter 22: INSERT gives the hidden rowid its value.
        if !t.columns[c].not_null || t.is_rowid(c) {
            continue;
        }
        if matches!(e, Some(TExpr::Const(v, _)) if *v != Value::Null) {
            continue;
        }
        g.fail_if_null(r, "23502", not_null_msg(t, c));
    }
}

/// Chapter 22: the hidden rowid of a new row, into register `rid`: one
/// more than the last key's (`last` finds it), or 1 in an empty table,
/// as SQLite numbers the rows of a rowid table. `kr` is a bytes
/// register free for the key.
fn next_rowid(g: &mut Gen, tc: u32, rid: u32, kr: u32) {
    let one = g.reg(Type::Int);
    let k = g.konst(Value::Int(1));
    g.op(Op::Load, [one, k, 0]);
    let empty = g.op(Op::Last, [tc, 0, 0]);
    g.op(Op::Key, [kr, tc, 0]);
    g.op(Op::KeyColumn, [rid, kr, 0]);
    g.op(Op::Add, [rid, rid, one]);
    let done = g.op(Op::Jump, [0, 0, 0]);
    let here = g.here();
    g.patch_label(empty, here);
    g.op(Op::Move, [rid, one, 0]);
    let here = g.here();
    g.patch_label(done, here);
}

/// The writes of one new row: the table, then each index. The row's
/// columns are in `k0..` (key) and `v0..` (value).
#[allow(clippy::too_many_arguments)]
fn write_row(
    g: &mut Gen,
    s: &Schema,
    tc: u32,
    ics: &[(usize, u32)],
    k0: u32,
    v0: u32,
    key: u32,
    row_reg: u32,
    cc: Option<u32>,
) {
    let t = &s.table;
    if t.rowid {
        next_rowid(g, tc, k0, key);
    }
    g.op(Op::MakeKey, [key, k0, t.key.len() as u32]);
    let nv = t.value_columns().len() as u32;
    if nv > 0 {
        g.op(Op::MakeRow, [row_reg, v0, nv]);
    }
    // `insert`, not `put`: a second row with the same key is an
    // error (23505), as a primary key promises.
    g.op(Op::Insert, [tc, key, row_reg]);
    // Chapter 19: the column copy too, in the same transaction.
    if let Some(cc) = cc {
        g.op(Op::ColPut, [cc, key, row_reg]);
    }
    let at = |c: usize| match t.place(c) {
        Place::Key(n) => k0 + n,
        Place::Value(n) => v0 + n,
    };
    for &(i, ic) in ics {
        let ik = index_key(g, s, i, &at);
        let iv = g.reg(Type::Bytes);
        g.op(Op::MakeRow, [iv, key, 1]);
        g.op(Op::Insert, [ic, ik, iv]);
    }
}

/// Chapter 19: a column cursor on the table's column copy, if it has
/// one, for `col_put` and `col_delete`; and the write noted for the
/// host's layout policy.
fn copy_cursor(g: &mut Gen, s: &Schema) -> Option<u32> {
    crate::note_use(&s.table.name, crate::Use::Write);
    s.copy.as_ref().map(|c| g.cursor(c, Mode::Columns))
}

/// The target columns of an INSERT: those named, or the first ones.
fn targets(
    i: &ast::Insert,
    t: &Table,
    width: usize,
) -> Result<Vec<usize>, SqlError> {
    let mut target: Vec<usize> = Vec::new();
    for c in &i.columns {
        let n = t.columns.iter().position(|x| x.name == c.name).ok_or_else(
            || {
                err(
                    "42703",
                    format!(
                        "column \"{}\" of table \"{}\" does not exist",
                        c.name, t.name
                    ),
                    c.pos,
                )
            },
        )?;
        if target.contains(&n) {
            return Err(err(
                "42701",
                format!("column \"{}\" specified more than once", c.name),
                c.pos,
            ));
        }
        if t.is_rowid(n) {
            return Err(rowid_written(c));
        }
        target.push(n);
    }
    // No column list: the first columns, as many as there are values
    // (PostgreSQL's rule; the others are NULL). Chapter 22: not the
    // hidden rowid.
    if target.is_empty() {
        target = (0..width.min(t.visible())).collect();
    }
    Ok(target)
}

/// Chapter 22: the hidden rowid is the database's to give.
fn rowid_written(c: &ast::Ident) -> SqlError {
    err(
        "428C9",
        format!(
            "column \"{}\" is the hidden key of a table without a primary \
             key: only INSERT gives it a value",
            c.name
        ),
        c.pos,
    )
}

pub fn insert(
    i: &ast::Insert,
    cat: &mut Catalog<'_>,
    opts: &crate::plan::Options,
) -> Result<Program, SqlError> {
    let s = schema(&i.table, cat)?;
    if let Some(q) = &i.query {
        return insert_select(i, q, s, cat, opts);
    }
    let t = &s.table;
    let target = targets(i, t, i.rows[0].len())?;
    let mut b = Binder::new(Scope::none());
    let mut rows: Vec<Vec<TExpr>> = Vec::new();
    for r in &i.rows {
        if r.len() != i.rows[0].len() {
            return Err(err(
                "42601",
                "VALUES lists must all be the same length",
                r.first().map_or(ast::Pos(0), |e| e.pos),
            ));
        }
        if r.len() != target.len() {
            let (more, at) = if r.len() > target.len() {
                ("expressions than target columns", r[target.len()].pos)
            } else {
                // The caret under the first column with no value.
                ("target columns than expressions", i.columns[r.len()].pos)
            };
            return Err(err("42601", format!("INSERT has more {more}"), at));
        }
        let mut out = Vec::new();
        for (e, &c) in r.iter().zip(&target) {
            let col = &t.columns[c];
            let v = b.bind(e, Some(col.ty))?;
            let v = coerce(v, col.ty, e.pos)
                .map_err(|_| mismatch(t, c, b.natural(e), e.pos))?;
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
    let all: Vec<usize> = (0..s.indexes.len()).collect();
    let ics = index_cursors(&mut g, &s, &all, None);
    let cc = copy_cursor(&mut g, &s);
    g.op(Op::Begin, [WRITE, 0, 0]);
    g.op(Op::Open, [c, 0, 0]);
    for &(_, ic) in &ics {
        g.op(Op::Open, [ic, 0, 0]);
    }
    if let Some(cc) = cc {
        g.op(Op::Open, [cc, 0, 0]);
    }
    // A table of key columns only stores the empty row, a constant.
    if vals.is_empty() {
        let k = g.konst(Value::Bytes(row::encode(&[])));
        g.op(Op::Load, [row_reg, k, 0]);
    }
    let at = |col: usize| match t.place(col) {
        Place::Key(n) => k0 + n,
        Place::Value(n) => v0 + n,
    };
    for r in &rows {
        for (e, &col) in r.iter().zip(&target) {
            g.compute(e, at(col));
        }
        let mut cols = (0..t.columns.len()).map(|c| {
            let e = target.iter().position(|&x| x == c).map(|j| &r[j]);
            let null = TExpr::Const(Value::Null, t.columns[c].ty);
            (c, e.or(Some(&null)).cloned(), at(c))
        });
        let list: Vec<(usize, Option<TExpr>, u32)> = cols.by_ref().collect();
        check_not_null(
            &mut g,
            t,
            &mut list.iter().map(|(c, e, r)| (*c, e.as_ref(), *r)),
        );
        write_row(&mut g, &s, c, &ics, k0, v0, key, row_reg, cc);
    }
    g.op(Op::Halt, [0, 0, 0]);
    Ok(g.finish())
}

fn mismatch(
    t: &Table,
    c: usize,
    natural: Result<Option<Type>, SqlError>,
    at: ast::Pos,
) -> SqlError {
    let col = &t.columns[c];
    err(
        "42804",
        format!(
            "column \"{}\" is of type {} but expression is of type {}",
            col.name,
            col.ty.name(),
            natural.ok().flatten().unwrap_or(col.ty).name()
        ),
        at,
    )
}

/// `INSERT INTO t SELECT ...`: the query's rows, written as they come;
/// or, when the query reads the table it writes, all read first (the
/// Halloween problem: a scan that met its own new rows would never end).
fn insert_select(
    i: &ast::Insert,
    q: &ast::Select,
    s: Schema,
    cat: &mut Catalog<'_>,
    opts: &crate::plan::Options,
) -> Result<Program, SqlError> {
    let bound = query::bind(q, cat, Vec::new())?;
    let t = &s.table;
    let target = targets(i, t, bound.items.len())?;
    if bound.items.len() != target.len() {
        let more = if bound.items.len() > target.len() {
            "expressions than target columns"
        } else {
            "target columns than expressions"
        };
        return Err(err(
            "42601",
            format!("INSERT has more {more}"),
            i.table.pos,
        ));
    }
    for (j, &c) in target.iter().enumerate() {
        let ty = bound.items[j].1.ty();
        let want = t.columns[c].ty;
        if ty != want && !(ty == Type::Int && want == Type::Float) {
            return Err(mismatch(t, c, Ok(Some(ty)), i.table.pos));
        }
    }
    let params: Vec<Type> = bound
        .params
        .iter()
        .enumerate()
        .map(|(n, t)| {
            t.ok_or_else(|| {
                crate::bind::undetermined(n as u32 + 1, ast::Pos(0))
            })
        })
        .collect::<Result<_, _>>()?;
    let mut g = Gen::new(format!("insert.{}", t.name));
    g.opts = *opts;
    g.params = g.regs(&params, true);
    let key_types: Vec<Type> = t.key.iter().map(|&k| t.columns[k].ty).collect();
    let vals = t.value_columns();
    let val_types: Vec<Type> = vals.iter().map(|&v| t.columns[v].ty).collect();
    let k0 = g.regs(&key_types, false);
    let v0 = g.regs(&val_types, false);
    let (key, row_reg) = (g.reg(Type::Bytes), g.reg(Type::Bytes));
    let tc = g.cursor(&t.name, Mode::Write);
    let all: Vec<usize> = (0..s.indexes.len()).collect();
    let ics = index_cursors(&mut g, &s, &all, None);
    let cc = copy_cursor(&mut g, &s);
    let same = bound.tables.iter().any(|x| x.0.table.name == t.name);
    let at = |col: usize| match t.place(col) {
        Place::Key(n) => k0 + n,
        Place::Value(n) => v0 + n,
    };
    let mut setup = |g: &mut Gen| {
        g.op(Op::Open, [tc, 0, 0]);
        for &(_, ic) in &ics {
            g.op(Op::Open, [ic, 0, 0]);
        }
        if let Some(cc) = cc {
            g.op(Op::Open, [cc, 0, 0]);
        }
        if vals.is_empty() {
            let k = g.konst(Value::Bytes(row::encode(&[])));
            g.op(Op::Load, [row_reg, k, 0]);
        }
    };
    let mut sink = |g: &mut Gen, out: u32| {
        for (j, &c) in target.iter().enumerate() {
            let op = if bound.items[j].1.ty() == t.columns[c].ty {
                Op::Move
            } else {
                Op::Cast
            };
            g.op(op, [at(c), out + j as u32, 0]);
        }
        let list: Vec<usize> = (0..t.columns.len()).collect();
        check_not_null(g, t, &mut list.iter().map(|&c| (c, None, at(c))));
        write_row(g, &s, tc, &ics, k0, v0, key, row_reg, cc);
    };
    query::generate(&mut g, &bound, WRITE, same, &mut setup, &mut sink);
    Ok(g.finish())
}

/// The table's key of the row a scan stands on: the `key` it read, or
/// one made from the key columns (a covering index gave them).
fn row_key(g: &mut Gen, s: &Schema, sc: &mut Scan) -> u32 {
    if let Some(k) = sc.regs.key {
        return k;
    }
    if sc.covering.is_some() {
        // Chapter 24: read the key columns from the index entry first.
        // UPDATE's first pass, which only collects keys (the Halloween
        // problem, chapter 14), had not read them: the keys it collected
        // were all NULL, found no row, and the UPDATE changed nothing.
        query::load(g, s, sc, &s.table.key);
        let regs: Vec<u32> = s
            .table
            .key
            .iter()
            .map(|&k| g.home[k].expect("loaded"))
            .collect();
        let tys: Vec<Type> =
            s.table.key.iter().map(|&k| s.table.columns[k].ty).collect();
        let dst = g.reg(Type::Bytes);
        query::make_key_into(g, dst, &regs, &tys, &vec![Dir::Asc; regs.len()]);
        return dst;
    }
    let k = g.reg(Type::Bytes);
    g.op(Op::Key, [k, sc.tc, 0]);
    sc.regs.key = Some(k);
    k
}

fn bind_filter(
    b: &mut Binder<'_>,
    w: &Option<ast::Expr>,
) -> Result<Vec<TExpr>, SqlError> {
    b.aggs = Err("WHERE");
    let Some(w) = w else { return Ok(Vec::new()) };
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
    Ok(c)
}

/// The columns' registers: one per stored column; a virtual column
/// (chapter 16) gets one when a test reads it.
fn homes(g: &mut Gen, t: &Table) {
    g.home = (0..t.width())
        .map(|c| (c < t.columns.len()).then(|| g.reg(t.ty(c))))
        .collect();
}

/// The columns `es` read get registers, if they have none yet.
fn homes_for(g: &mut Gen, t: &Table, es: &[TExpr]) {
    let mut cols = Vec::new();
    for e in es {
        e.columns(&mut cols);
    }
    for c in cols {
        if g.home[c].is_none() {
            g.home[c] = Some(g.reg(t.ty(c)));
        }
    }
}

pub fn delete(
    d: &ast::Delete,
    cat: &mut Catalog<'_>,
) -> Result<Program, SqlError> {
    let s = schema(&d.table, cat)?;
    let t = &s.table;
    let mut b = Binder::new(Scope::one(t, t.name.clone()));
    let filter = bind_filter(&mut b, &d.filter)?;
    let filter = virtualize(t, filter);
    let params = param_types(&b)?;
    let mut g = Gen::new(format!("delete.{}", t.name));
    g.params = g.regs(&params, true);
    let every: Vec<usize> = (0..t.columns.len()).collect();
    let (access, rest, line) = planned(&s, filter, &every);
    // The columns the tests read, then those the index entries need.
    let mut first = Vec::new();
    for e in &rest {
        e.columns(&mut first);
    }
    let mut used = first.clone();
    for ix in &s.indexes {
        let cols = ix.columns.iter().map(|c| t.stored_of(c.0));
        for c in cols.chain(t.key.iter().copied()) {
            if !used.contains(&c) {
                used.push(c);
            }
        }
    }
    g.home = vec![None; t.width()];
    for &c in &used {
        g.home[c] = Some(g.reg(t.ty(c)));
    }
    g.hoist = true;
    hoist_all(&mut g, &access, &rest, &[]);
    let (tc, ic) = query::cursors(&mut g, &s, &access, Mode::Write);
    let scan_ix = access.index().map(|i| (i, ic.expect("an index cursor")));
    let all: Vec<usize> = (0..s.indexes.len()).collect();
    let ics = index_cursors(&mut g, &s, &all, scan_ix);
    let cc = copy_cursor(&mut g, &s);
    g.op(Op::Begin, [WRITE, 0, 0]);
    open_all(&mut g, tc, &ics, ic);
    if let Some(cc) = cc {
        g.op(Op::Open, [cc, 0, 0]);
    }
    let mut sc = query::start(&mut g, &s, &access, tc, ic, &used, 0);
    query::load(&mut g, &s, &mut sc, &first);
    query::tests(&mut g, &mut sc, &rest);
    query::set_plan(vec![line(g.here())]);
    query::load(&mut g, &s, &mut sc, &used);
    let tk = row_key(&mut g, &s, &mut sc);
    let home = g.home.clone();
    let col = |c: usize| home[c].expect("loaded");
    for &(i, c) in &ics {
        let ik = index_key(&mut g, &s, i, &col);
        g.op(Op::Delete, [c, ik, 0]);
    }
    g.op(Op::Delete, [tc, tk, 0]);
    if let Some(cc) = cc {
        g.op(Op::ColDelete, [cc, tk, 0]);
    }
    query::finish(&mut g, sc);
    g.op(Op::Halt, [0, 0, 0]);
    Ok(g.finish())
}

/// The planner's access for an UPDATE or DELETE, the tests it leaves,
/// and its line of EXPLAIN QUERY PLAN, given where its rows come out.
fn planned(
    s: &Schema,
    filter: Vec<TExpr>,
    every: &[usize],
) -> (Access, Vec<TExpr>, impl Fn(u32) -> crate::PlanLine + use<>) {
    let step = crate::plan::single(s, filter, every);
    let crate::plan::How::Scan(access) = step.how else {
        unreachable!("one table has no join");
    };
    let names = query::column_names(&[(s, &s.table.name, 0)]);
    let mut text = query::describe(s, &s.table.name, 0, &access, &names, every);
    if !step.tests.is_empty() {
        let t: Vec<String> = step
            .tests
            .iter()
            .map(|e| crate::plan::text(e, &names))
            .collect();
        text = format!("{text}, filter {}", t.join(" AND "));
    }
    let est = query::est(step.rows, step.cost);
    let line = move |pc: u32| crate::PlanLine {
        text: text.clone(),
        est: est.clone(),
        pc: Some(pc),
    };
    (access, step.tests, line)
}

fn hoist_all(g: &mut Gen, access: &Access, rest: &[TExpr], more: &[&TExpr]) {
    for e in access.exprs().into_iter().chain(rest) {
        g.hoist(e);
    }
    for e in more {
        g.hoist(e);
    }
}

fn open_all(g: &mut Gen, tc: u32, ics: &[(usize, u32)], ic: Option<u32>) {
    g.op(Op::Open, [tc, 0, 0]);
    let mut opened = vec![tc];
    for c in ic.iter().copied().chain(ics.iter().map(|x| x.1)) {
        if !opened.contains(&c) {
            g.op(Op::Open, [c, 0, 0]);
            opened.push(c);
        }
    }
}

pub fn update(
    u: &ast::Update,
    cat: &mut Catalog<'_>,
) -> Result<Program, SqlError> {
    let s = schema(&u.table, cat)?;
    let t = &s.table;
    let mut b = Binder::new(Scope::one(t, t.name.clone()));
    b.aggs = Err("UPDATE");
    let mut set: Vec<(usize, TExpr)> = Vec::new();
    for (c, e) in &u.set {
        let n = t.columns.iter().position(|x| x.name == c.name).ok_or_else(
            || {
                err(
                    "42703",
                    format!(
                        "column \"{}\" of relation \"{}\" does not exist",
                        c.name, t.name
                    ),
                    c.pos,
                )
            },
        )?;
        if set.iter().any(|x| x.0 == n) {
            return Err(err(
                "42601",
                format!("multiple assignments to same column \"{}\"", c.name),
                c.pos,
            ));
        }
        if t.is_rowid(n) {
            return Err(rowid_written(c));
        }
        let ty = t.columns[n].ty;
        let v = b.bind(e, Some(ty))?;
        let v = coerce(v, ty, e.pos)
            .map_err(|_| mismatch(t, n, b.natural(e), e.pos))?;
        set.push((n, v));
    }
    let filter = bind_filter(&mut b, &u.filter)?;
    let filter = virtualize(t, filter);
    let params = param_types(&b)?;
    let mut g = Gen::new(format!("update.{}", t.name));
    g.params = g.regs(&params, true);
    let sets = |c: usize| set.iter().any(|x| x.0 == c);
    let moves_key = t.key.iter().any(|&k| sets(k));
    // The indexes whose entry changes: those on a column it sets, or
    // all of them when the key changes (every entry holds the key).
    let affected: Vec<usize> = (0..s.indexes.len())
        .filter(|&i| {
            moves_key
                || s.indexes[i].columns.iter().any(|c| sets(t.stored_of(c.0)))
        })
        .collect();
    let every: Vec<usize> = (0..t.columns.len()).collect();
    let (access, rest, line) = planned(&s, filter, &every);
    // The Halloween problem: if the walk is in an order the update
    // changes (the table's key, or an index it rewrites), a row could
    // move ahead of the scan and be met again. Then the keys of the rows
    // to change are collected first, in a sorter, and changed after.
    let walks_affected = access.index().is_some_and(|i| affected.contains(&i));
    let two_phase = moves_key || walks_affected;
    let mut first = Vec::new();
    for e in &rest {
        e.columns(&mut first);
    }
    let used: Vec<usize> = (0..t.columns.len()).collect();
    homes(&mut g, t);
    homes_for(&mut g, t, &rest);
    g.hoist = true;
    let set_exprs: Vec<&TExpr> = set.iter().map(|x| &x.1).collect();
    hoist_all(&mut g, &access, &rest, &set_exprs);
    let scan_mode = if two_phase { Mode::Read } else { Mode::Write };
    let tc = g.cursor(&t.name, Mode::Write);
    let ic = access.index().map(|i| {
        let m = if affected.contains(&i) {
            Mode::Write
        } else {
            scan_mode
        };
        let m = if two_phase { Mode::Read } else { m };
        g.cursor(&s.indexes[i].name, m)
    });
    let scan_ix = match (access.index(), ic) {
        (Some(i), Some(c)) if !two_phase && affected.contains(&i) => {
            Some((i, c))
        }
        _ => None,
    };
    let ics = index_cursors(&mut g, &s, &affected, scan_ix);
    let cs = two_phase.then(|| g.sorter());
    let cc = copy_cursor(&mut g, &s);
    g.op(Op::Begin, [WRITE, 0, 0]);
    open_all(&mut g, tc, &ics, ic);
    if let Some(cc) = cc {
        g.op(Op::Open, [cc, 0, 0]);
    }
    if let Some(cs) = cs {
        g.op(Op::Open, [cs, 0, 0]);
    }
    // Registers of the new row: the key's columns and the value's, in
    // order, so `make_key` and `make_row` take them as they are.
    let key_types: Vec<Type> = t.key.iter().map(|&k| t.columns[k].ty).collect();
    let vals = t.value_columns();
    let val_types: Vec<Type> = vals.iter().map(|&v| t.columns[v].ty).collect();
    let k0 = g.regs(&key_types, false);
    let v0 = g.regs(&val_types, false);
    let new_at = |c: usize| match t.place(c) {
        Place::Key(n) => k0 + n,
        Place::Value(n) => v0 + n,
    };
    let mut sc = query::start(&mut g, &s, &access, tc, ic, &used, 0);
    query::load(&mut g, &s, &mut sc, &first);
    query::tests(&mut g, &mut sc, &rest);
    query::set_plan(vec![line(g.here())]);
    let body = |g: &mut Gen, tk: u32| {
        let old = g.home.clone();
        for (c, e) in &set {
            g.compute(e, new_at(*c));
        }
        let mut list = set.iter().map(|(c, e)| (*c, Some(e), new_at(*c)));
        check_not_null(g, t, &mut list);
        for (c, home) in old.iter().enumerate().take(t.columns.len()) {
            if !sets(c) {
                g.op(Op::Move, [new_at(c), home.expect("loaded"), 0]);
            }
        }
        for &(i, ic) in &ics {
            let ik = index_key(g, &s, i, &|c| old[c].expect("loaded"));
            g.op(Op::Delete, [ic, ik, 0]);
        }
        let row_reg = g.reg(Type::Bytes);
        if vals.is_empty() {
            let k = g.konst(Value::Bytes(row::encode(&[])));
            g.op(Op::Load, [row_reg, k, 0]);
        } else {
            g.op(Op::MakeRow, [row_reg, v0, vals.len() as u32]);
        }
        let key = if moves_key {
            let nk = g.reg(Type::Bytes);
            g.op(Op::MakeKey, [nk, k0, t.key.len() as u32]);
            g.op(Op::Delete, [tc, tk, 0]);
            g.op(Op::Insert, [tc, nk, row_reg]);
            if let Some(cc) = cc {
                g.op(Op::ColDelete, [cc, tk, 0]);
                g.op(Op::ColPut, [cc, nk, row_reg]);
            }
            nk
        } else {
            g.op(Op::Put, [tc, tk, row_reg]);
            if let Some(cc) = cc {
                g.op(Op::ColPut, [cc, tk, row_reg]);
            }
            tk
        };
        for &(i, ic) in &ics {
            let ik = index_key(g, &s, i, &new_at);
            let iv = g.reg(Type::Bytes);
            g.op(Op::MakeRow, [iv, key, 1]);
            g.op(Op::Insert, [ic, ik, iv]);
        }
    };
    match cs {
        None => {
            query::load(&mut g, &s, &mut sc, &used);
            let tk = row_key(&mut g, &s, &mut sc);
            body(&mut g, tk);
            query::finish(&mut g, sc);
        }
        Some(cs) => {
            let tk = row_key(&mut g, &s, &mut sc);
            let empty = g.konst(Value::Bytes(row::encode(&[])));
            let e = g.reg(Type::Bytes);
            g.op(Op::Load, [e, empty, 0]);
            g.op(Op::Put, [cs, tk, e]);
            query::finish(&mut g, sc);
            // The second pass: each collected key, its row, the change.
            let done = g.op(Op::First, [cs, 0, 0]);
            let top = g.here();
            let k = g.reg(Type::Bytes);
            g.op(Op::Key, [k, cs, 0]);
            let miss = g.op(Op::SeekEq, [tc, k, 0]);
            homes(&mut g, t);
            let mut sc2 = Scan {
                tc,
                base: 0,
                step: None,
                top: 0,
                to_next: Vec::new(),
                to_end: Vec::new(),
                regs: query::Regs {
                    key: Some(k),
                    ..Default::default()
                },
                covering: None,
                group: None,
                to_group: Vec::new(),
                counted: None,
            };
            query::load(&mut g, &s, &mut sc2, &used);
            body(&mut g, k);
            let next = g.op(Op::Next, [cs, top, 0]) as u32;
            g.patch_label(miss, next);
            let end = g.here();
            g.patch_label(done, end);
        }
    }
    g.op(Op::Halt, [0, 0, 0]);
    Ok(g.finish())
}

/// Chapter 16: the paths of a filter that a path index holds, as its
/// virtual columns, so the planner can seek the index.
fn virtualize(t: &Table, filter: Vec<TExpr>) -> Vec<TExpr> {
    filter
        .into_iter()
        .map(|e| crate::json::virtualize(e, &[(t, 0)]))
        .collect()
}
