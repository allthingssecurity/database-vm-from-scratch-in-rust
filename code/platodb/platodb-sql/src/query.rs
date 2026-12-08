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
//! Chapter 14 chose the access by fixed rules (the longest prefix won).
//! Chapter 15 hands the choice to the planner (`plan.rs`), which also
//! joins tables: one loop per table, nested, each finding its rows by
//! its own access, or a hash join, whose table is read into a hash
//! table before any loop starts and probed from inside them.

use crate::bind::{AggDef, AggFn, Binder, Scope, TExpr, has_agg};
use crate::codegen::{Gen, READ};
use crate::index::Index;
use crate::plan::{self, How, Rel};
use crate::stats::TableStats;
use crate::table::{Column, Place, Table, sql_type};
use crate::{Catalog, PlanLine, SqlError, ast, conjuncts, result_name, schema};
use platodb_format::Value;
use platodb_format::key::Dir;
use platodb_vm::op::Op;
use platodb_vm::program::{Mode, Type};

/// A table and its indexes, as the catalog describes them.
#[derive(Debug, Clone)]
pub struct Schema {
    pub table: Table,
    pub indexes: Vec<Index>,
    /// What ANALYZE found (chapter 15), if it ran.
    pub stats: Option<TableStats>,
    /// Chapter 19: the keyspace of its column copy, if it has one.
    pub copy: Option<String>,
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
    /// Chapter 15: the rows whose first key columns are these values
    /// (perhaps none) and whose next column is within the bounds.
    Range(Option<usize>, Vec<TExpr>, Box<Bounds>),
    /// Chapter 18: a GRAPH_TABLE's walks. None: from the start vertices
    /// its own pattern finds; Some((col, value)): from the one vertex
    /// whose key is `value`, at the end of the pattern whose key is
    /// output column `col`.
    Walk(Option<(usize, Box<TExpr>)>),
    /// Chapter 19: every group of rows of the table's column copy, each
    /// narrowed first by the batch filters `column op value` (column
    /// numbered in the table), then its rows one at a time; or, when
    /// the bool says so, no rows one at a time: the aggregates fold the
    /// columns of each group (the query is all aggregates, and every
    /// condition is a batch filter).
    Columns(Vec<(usize, Op, TExpr)>, bool),
}

/// The ends of a range: a value and whether the end is included.
#[derive(Debug, Clone, Default)]
pub struct Bounds {
    pub lo: Option<(TExpr, bool)>,
    pub hi: Option<(TExpr, bool)>,
}

impl Access {
    /// The values the access seeks with.
    pub fn exprs(&self) -> Vec<&TExpr> {
        match self {
            Access::Full => Vec::new(),
            Access::Columns(b, _) => b.iter().map(|x| &x.2).collect(),
            Access::Walk(w) => w.iter().map(|x| &*x.1).collect(),
            Access::Seek(p) | Access::Prefix(_, p) => p.iter().collect(),
            Access::Range(_, p, b) => p
                .iter()
                .chain(b.lo.iter().map(|x| &x.0))
                .chain(b.hi.iter().map(|x| &x.0))
                .collect(),
        }
    }

    /// The index the access walks, if any.
    pub fn index(&self) -> Option<usize> {
        match self {
            Access::Prefix(i, _) | Access::Range(i, _, _) => *i,
            _ => None,
        }
    }
}

/// The access to one table and the tests it leaves for each row: the
/// planner's choice (chapter 15), by cost. With no statistics its
/// choices are chapter 14's: the whole key by `=` is a seek, then the
/// longest prefix of a key fixed by `=`; the planner adds ranges, and
/// prefers a covering index to the table's own key on a tie.
pub fn choose(
    s: &Schema,
    filter: Vec<TExpr>,
    need: &[usize],
) -> (Access, Vec<TExpr>) {
    plan::access(s, filter, need)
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
    /// The number of the table's first column (chapter 15: a join
    /// numbers the columns across its tables).
    pub base: usize,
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
    /// Chapter 19: a scan of a column copy: where its loop over groups
    /// starts, and the jumps that wait for the next group.
    pub group: Option<u32>,
    pub to_group: Vec<usize>,
    /// Chapter 22: a counted loop (generate_series): its counter and
    /// the register of its value, if the query reads it.
    pub counted: Option<(u32, Option<u32>)>,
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
    if let (Access::Columns(..), Some(copy)) = (access, &s.copy) {
        return (g.cursor(copy, Mode::Columns), None);
    }
    let tc = g.cursor(&s.table.name, mode);
    let ic = access.index().map(|i| g.cursor(&s.indexes[i].name, mode));
    (tc, ic)
}

/// Can the index give every column in `cols` from its key alone?
/// Chapter 24: not a float outside the primary key. A key keeps no sign
/// of zero (spec 3.2.3) and a row does, so a covering index would give
/// 0.0 where reading the row gives -0.0: the plan would change the
/// answer. (The table's own key loses the sign too, on every plan.)
pub fn covers(s: &Schema, i: usize, cols: &[usize]) -> bool {
    let ix = &s.indexes[i];
    let t = &s.table;
    cols.iter().all(|&c| {
        let in_key = t.key.contains(&c);
        (ix.reads(c) && (in_key || t.ty(c) != Type::Float))
            || (!ix.unique && in_key)
    })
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
    base: usize,
) -> Scan {
    let mut sc = Scan {
        tc,
        base,
        step: None,
        top: 0,
        to_next: Vec::new(),
        to_end: Vec::new(),
        regs: Regs::default(),
        covering: None,
        group: None,
        to_group: Vec::new(),
        counted: None,
    };
    match access {
        // Chapter 19: a loop over the groups, each narrowed by the batch
        // filters; then, unless the aggregates fold whole columns, a
        // loop over the rows they selected.
        Access::Columns(batch, vector) => {
            sc.to_end.push(g.op(Op::First, [tc, 0, 0]));
            sc.group = Some(g.here());
            for (col, cmp, e) in batch {
                let r = g.value(e);
                let sel = Op::sel_of(*cmp).expect("a comparison");
                g.op(sel, [tc, copy_column(&s.table, *col), r]);
            }
            if !vector {
                sc.to_group.push(g.op(Op::RowFirst, [tc, 0, 0]));
                sc.top = g.here();
                sc.step = Some(tc);
            }
        }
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
        Access::Range(which, parts, b) => {
            range(g, s, &mut sc, *which, parts, b, ic, need)
        }
        Access::Walk(_) => unreachable!("graph.rs writes a walk's loops"),
    }
    sc
}

/// Stage 1 for a range (chapter 15): a seek to the first key at or
/// after the prefix and the lower bound, then, at each entry, a check
/// that it is still under the prefix and not past the upper bound.
#[allow(clippy::too_many_arguments)]
fn range(
    g: &mut Gen,
    s: &Schema,
    sc: &mut Scan,
    which: Option<usize>,
    parts: &[TExpr],
    b: &Bounds,
    ic: Option<u32>,
    need: &[usize],
) {
    let tc = sc.tc;
    let dirs: Vec<Dir> = match which {
        None => vec![Dir::Asc; parts.len()],
        Some(i) => s.indexes[i].columns[..parts.len()]
            .iter()
            .map(|c| c.1)
            .collect(),
    };
    let col = match which {
        None => s.table.key[parts.len()],
        Some(i) => s.indexes[i].columns[parts.len()].0,
    };
    let ty = s.table.ty(col);
    let mut regs: Vec<u32> = parts.iter().map(|e| g.value(e)).collect();
    let maybe_null =
        |e: &TExpr| !matches!(e, TExpr::Const(v, _) if *v != Value::Null);
    let mut ends = Vec::new();
    for (e, &r) in parts.iter().zip(&regs) {
        if maybe_null(e) {
            ends.push(g.op(Op::JumpIfNull, [r, 0, 0]));
        }
    }
    let mut tys: Vec<Type> = parts.iter().map(TExpr::ty).collect();
    let pfx = (!parts.is_empty()).then(|| make_key(g, &regs, &tys, &dirs));
    let hi = b.hi.as_ref().map(|(e, incl)| {
        let r = g.value(e);
        if maybe_null(e) {
            ends.push(g.op(Op::JumpIfNull, [r, 0, 0]));
        }
        (r, *incl)
    });
    // Where the walk starts: at the lower bound, or past the NULLs,
    // which sort first (spec 3.2), so that no NULL is ever compared.
    let lo = match &b.lo {
        Some((e, _)) => {
            let r = g.value(e);
            if maybe_null(e) {
                ends.push(g.op(Op::JumpIfNull, [r, 0, 0]));
            }
            r
        }
        None => g.value(&TExpr::Const(Value::Null, ty)),
    };
    regs.push(lo);
    tys.push(ty);
    let mut sdirs = dirs.clone();
    sdirs.push(Dir::Asc);
    let from = make_key(g, &regs, &tys, &sdirs);
    let c = ic.unwrap_or(tc);
    sc.to_end.extend(ends);
    sc.to_end.push(g.op(Op::SeekGe, [c, from, 0]));
    sc.top = g.here();
    sc.step = Some(c);
    let k = g.reg(Type::Bytes);
    g.op(Op::Key, [k, c, 0]);
    let test = g.reg(Type::Bool);
    if let Some(pfx) = pfx {
        g.op(Op::StartsWith, [test, k, pfx]);
        sc.to_end.push(g.op(Op::JumpIfNot, [test, 0, 0]));
    }
    if b.lo.is_none() || hi.is_some() {
        let v = g.reg(ty);
        g.op(Op::KeyColumn, [v, k, parts.len() as u32]);
        if b.lo.is_none() {
            // The NULLs: `lo` was NULL, so the seek landed on them.
            sc.to_next.push(g.op(Op::JumpIfNull, [v, 0, 0]));
        }
        if let Some((h, incl)) = hi {
            g.op(if incl { Op::Le } else { Op::Lt }, [test, v, h]);
            sc.to_end.push(g.op(Op::JumpIfNot, [test, 0, 0]));
        }
    }
    match which {
        None => sc.regs.key = Some(k),
        Some(i) if covers(s, i, need) => sc.covering = Some((k, i)),
        Some(_) => {
            let j = g.op(Op::IndexSeek, [tc, c, 0]);
            sc.to_next.push(j);
        }
    }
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

/// Chapter 19: where column `col` of a table is in its column copy: the
/// key's parts come first, then the row's columns (spec 5.7).
pub fn copy_column(t: &Table, col: usize) -> u32 {
    match t.place(col) {
        Place::Key(n) => n,
        Place::Value(n) => t.key.len() as u32 + n,
    }
}

/// Reads the columns in `cols` not read yet, from the table's row or,
/// for a covering index, from the index's key.
pub fn load(g: &mut Gen, s: &Schema, sc: &mut Scan, cols: &[usize]) {
    let t = &s.table;
    for &global in cols {
        // Another table's column (chapter 15): loaded by its own step.
        if global < sc.base || global >= sc.base + t.width() {
            continue;
        }
        let col = global - sc.base;
        let Some(home) = g.home[global] else { continue };
        let done = g.p.code.iter().any(|i| {
            matches!(
                i.op,
                Op::Column | Op::KeyColumn | Op::JsonScalar | Op::Col
            ) && i.a[0] == home
        });
        if done {
            continue;
        }
        // Chapter 19: from the column copy, the row the cursor is on.
        if sc.group.is_some() {
            g.op(Op::Col, [home, sc.tc, copy_column(t, col)]);
            continue;
        }
        // Chapter 16: a path index's virtual column, computed from its
        // document, unless the index gives it (below).
        let from_index =
            sc.covering.is_some_and(|(_, i)| s.indexes[i].reads(col));
        if let Some(v) = t.virtual_of(col)
            && !from_index
        {
            let doc = sc.base + v.doc;
            if g.home[doc].is_none() {
                g.home[doc] = Some(g.reg(Type::Json));
            }
            load(g, s, sc, &[doc]);
            let d = g.home[doc].expect("loaded");
            let j = crate::json::virtual_expr(v, doc);
            crate::json::emit(g, &j, d, home);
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
        _ if sc.counted.is_some() => {
            let (ctr, value) = sc.counted.expect("counted");
            let at = g.here();
            if let Some(v) = value {
                let one = g.reg(Type::Int);
                let k = g.konst(Value::Int(1));
                g.op(Op::Load, [one, k, 0]);
                g.op(Op::Add, [v, v, one]);
            }
            g.op(Op::Loop, [ctr, sc.top, 0]);
            at
        }
        Some(c) if sc.group.is_some() => {
            g.op(Op::RowNext, [c, sc.top, 0]) as u32
        }
        Some(c) => g.op(Op::Next, [c, sc.top, 0]) as u32,
        None => g.here(),
    };
    for j in sc.to_next {
        g.patch_label(j, next);
    }
    // Chapter 19: the column copy's next group.
    if let Some(top) = sc.group {
        let n = g.op(Op::Next, [sc.tc, top, 0]) as u32;
        for j in sc.to_group {
            g.patch_label(j, n);
        }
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
    /// The tables of FROM (chapter 15), each with what the query calls
    /// it and the number of its first column; empty for no FROM.
    pub tables: Vec<(Schema, String, usize)>,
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
    /// Chapter 16: the JSON_TABLEs of FROM, whose tables come after
    /// every stored table's in `tables`.
    pub jts: Vec<JtBound>,
    /// Chapter 17: the GRAPH_TABLE of FROM, if any: its table is the
    /// last in `tables`.
    pub graph: Option<crate::graph::GraphBound>,
}

/// A JSON_TABLE, bound (chapter 16): its rows are the items of `path`
/// in `doc`, one loop inside the loops of the stored tables.
#[derive(Debug, Clone)]
pub struct JtBound {
    /// Its place in `Bound::tables`.
    pub table: usize,
    pub doc: TExpr,
    pub path: String,
    pub strict: bool,
    /// Per column: None for FOR ORDINALITY, else the function that
    /// computes it from the item (its `doc` is not read).
    pub cols: Vec<Option<crate::bind::JsonExpr>>,
    /// The conditions that read its columns: tested inside its loop.
    pub tests: Vec<TExpr>,
    /// Chapter 22: not a JSON_TABLE but `generate_series(start, stop)`:
    /// a counted loop (`loop`, spec 8.2.1) over the integers.
    pub series: Option<(i64, i64)>,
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
    let mut tables: Vec<(Schema, String, usize)> = Vec::new();
    let mut base = 0;
    // Chapter 16: the JSON_TABLEs go after the stored tables, so that
    // the planner's tables are the first ones; `from_order` keeps
    // FROM's order for `*`.
    // Chapter 17: so does a GRAPH_TABLE, after them all.
    // Chapter 22: a generate_series is a loop of its own like a
    // JSON_TABLE's, and goes with them.
    let looped =
        |f: &&ast::FromItem| f.table.json.is_some() || f.table.series.is_some();
    let pseudo = |f: &&ast::FromItem| looped(f) || f.table.graph.is_some();
    let stored: Vec<&ast::FromItem> =
        s.from.iter().filter(|f| !pseudo(f)).collect();
    let jt_items: Vec<&ast::FromItem> = s.from.iter().filter(looped).collect();
    let graph_items: Vec<&ast::FromItem> =
        s.from.iter().filter(|f| f.table.graph.is_some()).collect();
    if let Some(f) = graph_items.get(1).or(if jt_items.is_empty() {
        None
    } else {
        graph_items.first()
    }) {
        return Err(err(
            "0A000",
            "one GRAPH_TABLE per query, and not with JSON_TABLE, in platodb",
            f.table.name.pos,
        ));
    }
    let mut from_order = Vec::new();
    let (mut ns, mut nj) = (0, stored.len());
    for f in &s.from {
        if f.table.graph.is_some() {
            from_order.push(stored.len() + jt_items.len());
        } else if looped(&f) {
            from_order.push(nj);
            nj += 1;
        } else {
            from_order.push(ns);
            ns += 1;
        }
    }
    let mut params = params;
    let mut graph = None;
    for f in stored.iter().chain(&jt_items).chain(&graph_items) {
        let sch = match (&f.table.json, &f.table.graph) {
            (Some(j), _) => jt_schema(j, f.table.alias.as_ref())?,
            (None, None) if f.table.series.is_some() => {
                series_schema(f.table.alias.as_ref())
            }
            (None, Some(gt)) => {
                let (sch, gb) = crate::graph::bind(
                    gt,
                    f.table.alias.as_ref(),
                    base,
                    tables.len(),
                    cat,
                    &mut params,
                )?;
                graph = Some(gb);
                sch
            }
            (None, None) => schema(&f.table.name, cat)?,
        };
        let called = f.table.alias.as_ref().unwrap_or(&f.table.name);
        if tables.iter().any(|t| t.1 == called.name) {
            return Err(err(
                "42712",
                format!(
                    "table name \"{}\" specified more than once",
                    called.name
                ),
                called.pos,
            ));
        }
        // SQLite's limit, and its message: the planner keeps a set of
        // tables in the bits of one u64.
        if tables.len() == 64 {
            return Err(err(
                "54000",
                "at most 64 tables in a join",
                f.table.name.pos,
            ));
        }
        let n = sch.table.width();
        tables.push((sch, called.name.clone(), base));
        base += n;
    }
    let mut b = Binder::new(Scope {
        tables: tables
            .iter()
            .map(|x| (&x.0.table, x.1.clone(), x.2))
            .collect(),
    });
    b.params = params;
    // Chapter 16: each JSON_TABLE's document, which may read the
    // columns of the tables before it, and its columns' paths.
    let mut jts = Vec::new();
    for (k, f) in jt_items.iter().enumerate() {
        let ti = stored.len() + k;
        if let Some(se) = &f.table.series {
            b.aggs = Err("functions in FROM");
            let mut end = |e: &ast::Expr| -> Result<i64, SqlError> {
                match b.bind(e, Some(Type::Int))? {
                    TExpr::Const(Value::Int(n), _) => Ok(n),
                    _ => Err(err(
                        "0A000",
                        "generate_series takes two integer constants in \
                         platodb",
                        e.pos,
                    )),
                }
            };
            let (a, z) = (end(&se.0)?, end(&se.1)?);
            jts.push(JtBound {
                table: ti,
                doc: TExpr::Const(Value::Null, Type::Json),
                path: String::new(),
                strict: false,
                cols: Vec::new(),
                tests: Vec::new(),
                series: Some((a, z)),
            });
            continue;
        }
        let j = f.table.json.as_ref().expect("a JSON_TABLE");
        b.aggs = Err("functions in FROM");
        let doc = crate::json::bind_doc(&mut b, &j.doc, "JSON_TABLE")?;
        let mut cols = Vec::new();
        doc.columns(&mut cols);
        if cols.iter().any(|&c| c >= tables[ti].2) {
            return Err(err(
                "0A000",
                "JSON_TABLE reads only the tables before it in FROM, in \
                 platodb",
                j.doc.pos,
            ));
        }
        let p = crate::json::path(&j.path)?;
        let cols = j
            .columns
            .iter()
            .map(crate::json::jt_column)
            .collect::<Result<_, _>>()?;
        jts.push(JtBound {
            table: ti,
            doc,
            path: p.to_string(),
            strict: p.strict,
            cols,
            tests: Vec::new(),
            series: None,
        });
    }
    let tabs: Vec<(&Table, usize)> =
        tables.iter().map(|x| (&x.0.table, x.2)).collect();
    let vz = |e: TExpr| crate::json::virtualize(e, &tabs);
    // WHERE first: aggregates are not allowed there.
    b.aggs = Err("WHERE");
    // ON conditions first, in FROM's order (an inner join's ON keeps
    // what WHERE would keep), then WHERE's.
    let mut filter = Vec::new();
    let ons = s.from.iter().filter_map(|f| match &f.join {
        ast::Join::On(e) => Some((e, "JOIN/ON")),
        _ => None,
    });
    for (w, what) in ons.chain(s.filter.iter().map(|w| (w, "WHERE"))) {
        // PostgreSQL's words for the two places.
        b.aggs = Err(if what == "WHERE" {
            "WHERE"
        } else {
            "JOIN conditions"
        });
        let e = b.bind(w, Some(Type::Bool))?;
        if e.ty() != Type::Bool {
            return Err(err(
                "42804",
                format!(
                    "argument of {what} must be type bool, not type {}",
                    e.ty().name()
                ),
                w.pos,
            ));
        }
        conjuncts(vz(e), &mut filter);
    }
    b.aggs = Err("GROUP BY");
    let mut groups = Vec::new();
    for g in &s.group {
        // Chapter 24: an integer constant names a select item by its
        // position, as in PostgreSQL (and ORDER BY 1 above); any other
        // constant is refused. Before, GROUP BY 1 made one group of every
        // row, an answer no other database gives.
        let g = match &g.kind {
            ast::Kind::Int(n) => {
                let item = usize::try_from(*n)
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|i| s.items.get(i));
                match item {
                    Some(ast::Item::Expr { expr, .. }) => expr,
                    Some(ast::Item::Star(_)) => {
                        return Err(err(
                            "0A000",
                            "GROUP BY a position of * is not supported \
                             in platodb",
                            g.pos,
                        ));
                    }
                    None => {
                        return Err(err(
                            "42P10",
                            format!(
                                "GROUP BY position {n} is not in select list"
                            ),
                            g.pos,
                        ));
                    }
                }
            }
            ast::Kind::Null
            | ast::Kind::Bool(_)
            | ast::Kind::Float(_)
            | ast::Kind::Str(_)
            | ast::Kind::Bytes(_) => {
                return Err(err(
                    "42601",
                    "non-integer constant in GROUP BY",
                    g.pos,
                ));
            }
            _ => g,
        };
        groups.push(vz(b.bind(g, None)?));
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
                if tables.is_empty() {
                    return Err(err(
                        "42601",
                        "SELECT * with no tables specified is not valid",
                        *at,
                    ));
                }
                for &t in &from_order {
                    let (sch, _, base) = &tables[t];
                    // Chapter 22: not a hidden rowid.
                    let shown = sch.table.visible();
                    for (i, c) in
                        sch.table.columns.iter().take(shown).enumerate()
                    {
                        items.push((
                            c.name.clone(),
                            TExpr::Column(base + i, c.ty),
                            *at,
                        ));
                    }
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
                items.push((name, vz(b.bind(expr, want)?), expr.pos));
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
            Some((vz(e), h.pos))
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
            _ => SortKey::Expr(vz(b.bind(&o.expr, None)?)),
        };
        order.push((key, o.desc, o.nulls_first.unwrap_or(o.desc), o.expr.pos));
    }
    let aggs: Vec<AggDef> = std::mem::replace(&mut b.aggs, Err("LIMIT"))
        .unwrap_or_default()
        .into_iter()
        .map(|mut a| {
            a.arg = a.arg.map(&vz);
            a
        })
        .collect();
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
                ungrouped(&e, &tables, at)?;
                Ok((n, e))
            } else {
                Ok((n, e))
            }
        })
        .collect::<Result<_, SqlError>>()?;
    let having = match having {
        Some((e, at)) => {
            let e = e.grouped(&groups);
            ungrouped(&e, &tables, at)?;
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
                    ungrouped(&e, &tables, at)?;
                    SortKey::Expr(e)
                }
                k => k,
            };
            Ok((k, d, n))
        })
        .collect::<Result<_, SqlError>>()?;
    if grouped && tables.is_empty() {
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
        tables: tables.clone(),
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
        jts,
        graph,
    })
}

/// PostgreSQL's 42803: a column a grouped query reads outside both its
/// GROUP BY expressions and its aggregates.
fn ungrouped(
    e: &TExpr,
    tables: &[(Schema, String, usize)],
    at: ast::Pos,
) -> Result<(), SqlError> {
    let mut cols = Vec::new();
    e.columns(&mut cols);
    let Some(&c) = cols.first() else {
        return Ok(());
    };
    let Some((s, _, base)) = tables.iter().rev().find(|x| c >= x.2) else {
        return Ok(());
    };
    let t = &s.table;
    Err(err(
        "42803",
        format!(
            "column \"{}.{}\" must appear in the GROUP BY clause or be \
             used in an aggregate function",
            t.name,
            t.col_name(c - base)
        ),
        at,
    ))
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
    if q.tables.is_empty() {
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
        set_plan(vec![PlanLine {
            text: "no table: one row".into(),
            est: String::new(),
            pc: None,
        }]);
        return;
    };
    let sorted = !q.order.is_empty() || materialize;
    let direct = !q.grouped && !sorted;
    // Chapter 16: the planner plans the stored tables; each JSON_TABLE
    // is a loop inside theirs, and a condition that reads its columns
    // is tested in it (in the last such loop, if it reads several).
    // Chapter 17 made a GRAPH_TABLE a nest of loops inside theirs too;
    // chapter 18 gives it to the planner as one more relation, with the
    // conditions on its columns, so it can go first and feed the tables.
    let n_stored = q.tables.len() - q.jts.len() - q.graph.is_some() as usize;
    let jt_base = q.tables.get(n_stored).map_or(usize::MAX, |t| t.2);
    let mut jts = q.jts.clone();
    let mut graph = q.graph.clone();
    let mut filter = Vec::new();
    for e in &q.filter {
        let mut cols = Vec::new();
        e.columns(&mut cols);
        match cols.iter().filter(|&&c| c >= jt_base).max() {
            None => filter.push(e.clone()),
            Some(_) if graph.is_some() => filter.push(e.clone()),
            Some(&c) => {
                let k = jts
                    .iter()
                    .rposition(|j| c >= q.tables[j.table].2)
                    .expect("a JSON_TABLE's column");
                jts[k].tests.push(e.clone());
            }
        }
    }
    let mut need = Vec::new();
    for j in &jts {
        j.doc.columns(&mut need);
    }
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
    let mut rels: Vec<Rel> = q.tables[..n_stored]
        .iter()
        .map(|(s, called, base)| Rel {
            s,
            called: called.clone(),
            base: *base,
            walk: None,
        })
        .collect();
    // The walk is relation `n_stored`, as its table is `q.tables`'s.
    let walk_rel = graph.as_ref().map(|gb| {
        let (s, called, base) = &q.tables[gb.table];
        rels.push(Rel {
            s,
            called: called.clone(),
            base: *base,
            walk: Some(crate::graph::estimate(gb, &g.opts)),
        });
        rels.len() - 1
    });
    let width: usize =
        q.tables.iter().map(|t| t.0.table.width()).sum::<usize>()
            + graph.as_ref().map_or(0, |gb| gb.width);
    let col_ty = |c: usize| {
        let (s, _, base) =
            q.tables.iter().rev().find(|t| c >= t.2).expect("a table");
        s.table.ty(c - base)
    };
    let mut pl = if rels.is_empty() {
        plan::Plan {
            steps: Vec::new(),
            rows: 1.0,
            cost: 0.0,
        }
    } else {
        plan::plan(&rels, filter.clone(), &need, &g.opts)
    };
    // Chapter 19: a query of one table that only reads may scan its
    // column copy instead, if it has one and that costs less.
    if mode == crate::codegen::READ
        && !materialize
        && q.tables.len() == 1
        && rels.len() == 1
        && rels[0].walk.is_none()
        && let Some((access, tests, cost)) =
            column_scan(q, &rels[0], &filter, &need, pl.cost, &g.opts)
    {
        pl.steps[0].how = How::Scan(access);
        pl.steps[0].tests = tests;
        pl.steps[0].cost = cost;
        pl.cost = cost;
    }
    // The tables scanned whole, for the host's layout policy.
    for st in &pl.steps {
        let rel = &rels[st.rel];
        if rel.walk.is_some() {
            continue;
        }
        let rows = rel.rows();
        match &st.how {
            How::Scan(Access::Full)
            | How::Hash {
                build: Access::Full,
                ..
            } => crate::note_use(
                &rel.s.table.name,
                crate::Use::Scan {
                    rows,
                    columns: false,
                },
            ),
            How::Scan(Access::Columns(..)) => crate::note_use(
                &rel.s.table.name,
                crate::Use::Scan {
                    rows,
                    columns: true,
                },
            ),
            _ => {}
        }
    }
    let vector = matches!(
        pl.steps.first().map(|s| &s.how),
        Some(How::Scan(Access::Columns(_, true)))
    );
    // The walk's step: the conditions the planner placed there are tested
    // in its innermost loop, where its output columns are known.
    let walk_step =
        walk_rel.and_then(|w| pl.steps.iter().position(|s| s.rel == w));
    if let (Some(gb), Some(k)) = (graph.as_mut(), walk_step) {
        gb.tests = pl.steps[k].tests.clone();
    }
    g.home = vec![None; width];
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
    // The columns the tests read, step by step (and those a step's seek
    // or hash key reads from the steps before), then all the columns
    // the rows need.
    let mut used = Vec::new();
    for st in &pl.steps {
        for e in &st.tests {
            e.columns(&mut used);
        }
        match &st.how {
            How::Scan(a) => {
                for e in a.exprs() {
                    e.columns(&mut used);
                }
            }
            How::Hash {
                build,
                build_tests,
                keys,
                ..
            } => {
                for e in build.exprs().into_iter().chain(build_tests) {
                    e.columns(&mut used);
                }
                for (b, p) in keys {
                    b.columns(&mut used);
                    p.columns(&mut used);
                }
            }
        }
    }
    for j in &jts {
        j.doc.columns(&mut used);
        for e in &j.tests {
            e.columns(&mut used);
        }
    }
    for e in graph.iter().flat_map(|gb| &gb.tests) {
        e.columns(&mut used);
    }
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
            g.home[c] = Some(g.reg(col_ty(c)));
        }
    }
    // Each table's columns as a step stores and reads them: in a hash
    // table's rows, in this order.
    let owned = |r: usize| -> Vec<usize> {
        let (s, _, base) = &q.tables[r];
        used.iter()
            .copied()
            .filter(|&c| c >= *base && c < base + s.table.width())
            .collect()
    };
    let local = |r: usize| -> Vec<usize> {
        let base = q.tables[r].2;
        owned(r).into_iter().map(|c| c - base).collect()
    };
    g.hoist = true;
    for st in &pl.steps {
        match &st.how {
            How::Scan(a) => {
                for e in a.exprs() {
                    g.hoist(e);
                }
            }
            How::Hash {
                build,
                build_tests,
                keys,
                ..
            } => {
                for e in build.exprs().into_iter().chain(build_tests) {
                    g.hoist(e);
                }
                for (b, p) in keys {
                    g.hoist(b);
                    g.hoist(p);
                }
            }
        }
        for e in &st.tests {
            g.hoist(e);
        }
    }
    for e in &per_row {
        g.hoist(e);
    }
    for j in &jts {
        g.hoist(&j.doc);
        for e in j
            .tests
            .iter()
            .chain(j.cols.iter().flatten().flat_map(|c| c.defaults()))
        {
            g.hoist(e);
        }
        if j.cols.iter().any(Option::is_none) {
            g.hoist(&TExpr::Const(Value::Int(1), Type::Int));
        }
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
    let drive = walk_step.and_then(|k| match &pl.steps[k].how {
        How::Scan(Access::Walk(Some((c, e)))) => Some((*c, &**e)),
        _ => None,
    });
    let gplan = graph.as_ref().map(|gb| crate::graph::prepare(g, gb, drive));
    // Read cursors, also in the write transaction of an INSERT ...
    // SELECT: the query only reads. A hash join's step has a hash
    // table too.
    // (The walk's step has none here: graph.rs declared its cursors.)
    let mut curs: Vec<(u32, Option<u32>, Option<u32>)> = Vec::new();
    for st in &pl.steps {
        let s = &q.tables[st.rel].0;
        if Some(st.rel) == walk_rel {
            curs.push((u32::MAX, None, None));
            continue;
        }
        curs.push(match &st.how {
            How::Scan(a) => {
                let (tc, ic) = cursors(g, s, a, Mode::Read);
                (tc, ic, None)
            }
            How::Hash { build, .. } => {
                let (tc, ic) = cursors(g, s, build, Mode::Read);
                (tc, ic, Some(g.cursor("", Mode::Hash)))
            }
        });
    }
    g.op(Op::Begin, [mode, 0, 0]);
    for &(tc, ic, h) in curs.iter().filter(|c| c.0 != u32::MAX) {
        for c in [Some(tc), ic, h].into_iter().flatten() {
            g.op(Op::Open, [c, 0, 0]);
        }
    }
    for c in gplan.iter().flat_map(|gp| gp.open.iter()) {
        g.op(Op::Open, [*c, 0, 0]);
    }
    setup(g);
    // Chapter 23: GROUP BY in a group table when the groups the planner
    // expects fit in query memory (as PostgreSQL chooses a HashAgg),
    // else in a sorter; ORDER BY with a constant LIMIT in a top-N
    // sorter, which keeps only the first LIMIT + OFFSET rows.
    let run_len = q.groups.len()
        + q.aggs.len()
        + q.aggs.iter().filter(|a| a.f == AggFn::Avg).count();
    let expect = plan::groups(&rels, &q.groups, pl.rows);
    let bytes = plan::group_bytes(run_len, 16.0 * q.groups.len() as f64);
    let hashed = q.grouped
        && !q.groups.is_empty()
        && g.opts.hash_agg
        && (expect * bytes <= g.opts.memory as f64 || g.opts.always_hash_agg);
    let top = top_n(q, &g.opts).filter(|_| sorted && !materialize);
    let cg = (q.grouped && !q.groups.is_empty()).then(|| {
        if hashed {
            g.cursor("", Mode::Group)
        } else {
            g.sorter()
        }
    });
    let cs = sorted.then(|| match top {
        Some(n) => g.cursor(&format!("top {n}"), Mode::Sort),
        None => g.sorter(),
    });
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
    // Hash joins, part one: each hash table filled from its table, by
    // the access the planner chose and the tests on that table alone,
    // each row under the key of its join columns.
    let mut puts: Vec<Option<u32>> = vec![None; pl.steps.len()];
    for (i, st) in pl.steps.iter().enumerate() {
        let How::Hash {
            build,
            build_tests,
            keys,
            ..
        } = &st.how
        else {
            continue;
        };
        let (s, _, base) = &q.tables[st.rel];
        let (tc, ic, h) = curs[i];
        let mut sc = start(g, s, build, tc, ic, &local(st.rel), *base);
        let mut first = Vec::new();
        for e in build_tests {
            e.columns(&mut first);
        }
        load(g, s, &mut sc, &first);
        tests(g, &mut sc, build_tests);
        load(g, s, &mut sc, &used);
        // A NULL never equals anything: such a row joins nothing.
        let regs: Vec<u32> = keys.iter().map(|k| g.value(&k.0)).collect();
        for &r in &regs {
            sc.to_next.push(g.op(Op::JumpIfNull, [r, 0, 0]));
        }
        let tys: Vec<Type> = keys.iter().map(|k| k.0.ty()).collect();
        let k = make_key(g, &regs, &tys, &vec![Dir::Asc; regs.len()]);
        let cols = owned(st.rel);
        let ctys: Vec<Type> = cols.iter().map(|&c| col_ty(c)).collect();
        let first = g.regs(&ctys, false);
        for (j, &c) in cols.iter().enumerate() {
            let home = g.home[c].expect("loaded");
            g.op(Op::Move, [first + j as u32, home, 0]);
        }
        let row = g.reg(Type::Bytes);
        g.op(Op::MakeRow, [row, first, cols.len() as u32]);
        puts[i] =
            Some(g.op(Op::Put, [h.expect("a hash table"), k, row]) as u32);
        finish(g, sc);
    }
    // Part two runs once per batch of the hash tables that spilled
    // (`next_batch` at the end jumps back here); with none, once.
    let pass_top = g.here();
    let mut scans = Vec::new();
    let mut marks: Vec<Option<u32>> = Vec::new();
    let mut graph_lines = Vec::new();
    for (i, st) in pl.steps.iter().enumerate() {
        let (s, _, base) = &q.tables[st.rel];
        let (tc, ic, h) = curs[i];
        // Chapter 18: the walk's loops, where the planner put them.
        if Some(st.rel) == walk_rel {
            let (Some(gb), Some(gp)) = (&graph, &gplan) else {
                unreachable!("a walk's step has its graph");
            };
            let tables: Vec<(&Schema, &str, usize)> =
                q.tables.iter().map(|t| (&t.0, t.1.as_str(), t.2)).collect();
            let mut names = column_names(&tables);
            crate::graph::names(gb, &mut names);
            let lead = match &st.how {
                _ if i == 0 => "",
                How::Scan(Access::Walk(Some(_))) => "nested loop, ",
                _ => "nested loop, each time ",
            };
            let mut gmarks = Vec::new();
            graph_lines = crate::graph::emit(
                g,
                gb,
                gp,
                *base,
                &names,
                i + 1,
                lead,
                &mut scans,
                &mut gmarks,
            );
            marks.push(None);
            continue;
        }
        match &st.how {
            How::Scan(a) => {
                let mut sc = start(g, s, a, tc, ic, &local(st.rel), *base);
                let mut first = Vec::new();
                for e in &st.tests {
                    e.columns(&mut first);
                }
                load(g, s, &mut sc, &first);
                tests(g, &mut sc, &st.tests);
                marks.push(Some(g.here()));
                // Chapter 19: folded a column at a time, no row is read.
                if !vector {
                    load(g, s, &mut sc, &used);
                }
                scans.push(sc);
            }
            How::Hash { keys, .. } => {
                let h = h.expect("a hash table");
                let mut sc = Scan {
                    tc: h,
                    base: *base,
                    step: Some(h),
                    top: 0,
                    to_next: Vec::new(),
                    to_end: Vec::new(),
                    regs: Regs::default(),
                    covering: None,
                    group: None,
                    to_group: Vec::new(),
                    counted: None,
                };
                let regs: Vec<u32> =
                    keys.iter().map(|k| g.value(&k.1)).collect();
                for &r in &regs {
                    sc.to_end.push(g.op(Op::JumpIfNull, [r, 0, 0]));
                }
                let tys: Vec<Type> = keys.iter().map(|k| k.1.ty()).collect();
                let k = make_key(g, &regs, &tys, &vec![Dir::Asc; regs.len()]);
                sc.to_end.push(g.op(Op::SeekEq, [h, k, 0]));
                sc.top = g.here();
                let v = g.reg(Type::Bytes);
                g.op(Op::Value, [v, h, 0]);
                for (j, c) in owned(st.rel).into_iter().enumerate() {
                    let home = g.home[c].expect("a column of the row");
                    g.op(Op::Column, [home, v, j as u32]);
                }
                tests(g, &mut sc, &st.tests);
                marks.push(Some(g.here()));
                scans.push(sc);
            }
        }
    }
    // Chapter 16: each JSON_TABLE's loop, over the items of its path in
    // its document: per item, its columns, then the conditions on them.
    for j in &jts {
        let base = q.tables[j.table].2;
        if let Some((a, z)) = j.series {
            let sc = series_loop(g, a, z, g.home[base], &j.tests);
            marks.push(Some(g.here()));
            scans.push(sc);
            continue;
        }
        let doc = g.value(&j.doc);
        let c = g.cursor(&j.path, Mode::Items);
        let mut sc = Scan {
            tc: c,
            base,
            step: Some(c),
            top: 0,
            to_next: Vec::new(),
            to_end: Vec::new(),
            regs: Regs::default(),
            covering: None,
            group: None,
            to_group: Vec::new(),
            counted: None,
        };
        // A strict path's error gives no rows (PostgreSQL's EMPTY ON
        // ERROR for JSON_TABLE); a lax path has none.
        let at = g.op(Op::JsonPath, [c, doc, 0]);
        if j.strict {
            sc.to_end.push(at);
        } else {
            g.patch_label(at, at as u32 + 1);
        }
        for (k, col) in j.cols.iter().enumerate() {
            if let (None, Some(home)) = (col, g.home[base + k]) {
                let z = g.konst(Value::Int(0));
                g.op(Op::Load, [home, z, 0]);
            }
        }
        sc.to_end.push(g.op(Op::First, [c, 0, 0]));
        sc.top = g.here();
        let item = g.reg(Type::Json);
        g.op(Op::Value, [item, c, 0]);
        for (k, col) in j.cols.iter().enumerate() {
            let Some(home) = g.home[base + k] else {
                continue;
            };
            match col {
                None => {
                    let one = g.constant(Value::Int(1), Type::Int);
                    g.op(Op::Add, [home, home, one]);
                }
                Some(x) => crate::json::emit(g, x, item, home),
            }
        }
        tests(g, &mut sc, &j.tests);
        marks.push(Some(g.here()));
        scans.push(sc);
    }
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
    } else if let Some(cg) = cg
        && hashed
    {
        // Stage 3, chapter 23: the row's group made current in the
        // group table; a new group takes its values from this, its first
        // row, and starts its aggregates; then each takes the row's
        // argument, as without groups.
        let gtys: Vec<Type> = q.groups.iter().map(TExpr::ty).collect();
        let first = g.regs(&gtys, false);
        for (i, e) in q.groups.iter().enumerate() {
            g.compute(e, first + i as u32);
        }
        let args: Vec<Option<u32>> = q
            .aggs
            .iter()
            .map(|a| a.arg.as_ref().map(|e| g.value(e)))
            .collect();
        let k = g.reg(Type::Bytes);
        g.op(Op::MakeKey, [k, first, q.groups.len() as u32]);
        let g0 = g.regs(&gtys, false);
        g.groups = (0..q.groups.len() as u32).map(|i| g0 + i).collect();
        let old = g.op(Op::Group, [cg, k, 0]);
        for i in 0..q.groups.len() as u32 {
            g.op(Op::Move, [g0 + i, first + i, 0]);
        }
        agg.reset(g);
        let here = g.here();
        g.patch_label(old, here);
        agg.step(g, &args);
        // The registers each group keeps, in the cursor's declaration.
        let mut run: Vec<u32> = g.groups.clone();
        run.extend(&agg.acc);
        run.extend(agg.count.iter().flatten());
        let names: Vec<String> = run.iter().map(|r| format!("r{r}")).collect();
        g.p.cursors[cg as usize].keyspace = names.join(" ");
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
    } else if vector {
        // Chapter 19: each aggregate takes a whole group's column in
        // one instruction, with `step`'s rules.
        let (tc, ..) = curs[0];
        let t = &q.tables[0].0.table;
        agg.fold(g, q, tc, &|c| copy_column(t, c));
    } else {
        let args: Vec<Option<u32>> = q
            .aggs
            .iter()
            .map(|a| a.arg.as_ref().map(|e| g.value(e)))
            .collect();
        agg.step(g, &args);
    }
    // The loops' ends, innermost first, then a jump back for the next
    // batch of each hash table that spilled.
    for sc in scans.into_iter().rev() {
        finish(g, sc);
    }
    for &(_, _, h) in curs.iter().rev() {
        if let Some(h) = h {
            g.op(Op::NextBatch, [h, pass_top, 0]);
        }
    }
    let walk = walk_step.map(|k| (k, graph_lines));
    let stages = Stages {
        groups: hashed.then_some(expect),
        top,
    };
    set_plan(plan_lines(q, &pl, &marks, &puts, &jts, walk, stages));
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
            // Chapter 23: each group in key order, its registers loaded.
            Some(cg) if hashed => {
                let empty = g.op(Op::First, [cg, 0, 0]);
                let top = g.here();
                finish_group(g, &agg, &mut lim, sink);
                g.op(Op::Next, [cg, top, 0]);
                let end = g.here();
                g.patch_label(empty, end);
            }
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

/// Chapter 19: a scan of the table's column copy for a query of one
/// table, if it has one, the host allows it, and it costs less than
/// `row_cost`: the access, the tests left for each row, and the cost.
/// A condition `column op value` (a value of no column, of the
/// column's type) is a batch filter; the others are tested row by row.
fn column_scan(
    q: &Bound,
    rel: &Rel,
    filter: &[TExpr],
    need: &[usize],
    row_cost: f64,
    opts: &plan::Options,
) -> Option<(Access, Vec<TExpr>, f64)> {
    let (s, t) = (rel.s, &rel.s.table);
    if s.copy.is_none() || !opts.columns {
        return None;
    }
    let stored = |c: usize| c < t.columns.len();
    if !need.iter().all(|&c| stored(c)) {
        return None;
    }
    let mut batch = Vec::new();
    let mut rest = Vec::new();
    for e in filter {
        let b = plan::col_cmp(e).filter(|(c, _, other)| {
            let mut cols = Vec::new();
            other.columns(&mut cols);
            stored(*c) && cols.is_empty() && other.ty() == t.ty(*c)
        });
        match b {
            Some((c, op, other)) => batch.push((c, op, other.clone())),
            None => rest.push(e.clone()),
        }
    }
    let plain = |a: &crate::bind::AggDef| match &a.arg {
        None => true,
        Some(TExpr::Column(c, _)) => stored(*c),
        Some(_) => false,
    };
    let vector = q.grouped
        && q.groups.is_empty()
        && rest.is_empty()
        && q.aggs.iter().all(plain);
    let mut cols = need.to_vec();
    cols.sort();
    cols.dedup();
    let cost = plan::columns_cost(rel.rows(), cols.len());
    (cost < row_cost).then_some((Access::Columns(batch, vector), rest, cost))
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

    /// Chapter 19: the selected rows of a group of the column copy on
    /// cursor `c`, folded into each aggregate a column at a time:
    /// `sel_count` for count(*), `col_count`, `col_sum`, `col_min`,
    /// `col_max` for the others (avg: a sum and a count).
    fn fold(&self, g: &mut Gen, q: &Bound, c: u32, at: &dyn Fn(usize) -> u32) {
        for (i, &acc) in self.acc.iter().enumerate() {
            let n = match &q.aggs[i].arg {
                Some(TExpr::Column(col, _)) => at(*col),
                _ => 0,
            };
            match self.kinds[i] {
                AggFn::CountStar => g.op(Op::SelCount, [acc, c, 0]),
                AggFn::Count => g.op(Op::ColCount, [acc, c, n]),
                AggFn::Sum => g.op(Op::ColSum, [acc, c, n]),
                AggFn::Avg => {
                    let cnt = self.count[i].expect("avg counts");
                    g.op(Op::ColCount, [cnt, c, n]);
                    g.op(Op::ColSum, [acc, c, n])
                }
                AggFn::Min => g.op(Op::ColMin, [acc, c, n]),
                AggFn::Max => g.op(Op::ColMax, [acc, c, n]),
            };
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

/// Leaves the plan's lines for EXPLAIN QUERY PLAN (`lib.rs`).
pub fn set_plan(lines: Vec<PlanLine>) {
    crate::PLAN.with(|l| *l.borrow_mut() = lines);
}

/// What each column is called in plan text: `u.city` in a join, `city`
/// alone.
pub fn column_names(tables: &[(&Schema, &str, usize)]) -> Vec<String> {
    let mut names = Vec::new();
    for (s, called, _) in tables {
        for c in 0..s.table.width() {
            let name = s.table.col_name(c);
            names.push(match s.table.virtual_of(c) {
                Some(v) if tables.len() > 1 => {
                    v.text_in(&s.table, Some(called))
                }
                _ if tables.len() > 1 => format!("{called}.{name}"),
                _ => name,
            });
        }
    }
    names
}

/// One access in words: `scan users AS u`, `seek posts AS p by index
/// posts_author (p.author = u.id)`.
pub fn describe(
    s: &Schema,
    called: &str,
    base: usize,
    access: &Access,
    names: &[String],
    need: &[usize],
) -> String {
    let t = &s.table;
    let mut who = t.name.clone();
    if called != t.name {
        who = format!("{who} AS {called}");
    }
    let text = |e: &TExpr| plan::text(e, names);
    let key_cols: Vec<usize> = match access.index() {
        None => t.key.clone(),
        Some(i) => s.indexes[i].columns.iter().map(|c| c.0).collect(),
    };
    let mut conds: Vec<String> = Vec::new();
    let parts: &[TExpr] = match access {
        Access::Full | Access::Walk(_) | Access::Columns(..) => &[],
        Access::Seek(p) | Access::Prefix(_, p) | Access::Range(_, p, _) => p,
    };
    for (k, e) in key_cols.iter().zip(parts) {
        conds.push(format!("{} = {}", names[base + k], text(e)));
    }
    if let Access::Range(_, p, b) = access {
        let col = &names[base + key_cols[p.len()]];
        if let Some((e, incl)) = &b.lo {
            conds.push(format!(
                "{col} {} {}",
                if *incl { ">=" } else { ">" },
                text(e)
            ));
        }
        if let Some((e, incl)) = &b.hi {
            conds.push(format!(
                "{col} {} {}",
                if *incl { "<=" } else { "<" },
                text(e)
            ));
        }
    }
    let by = match access.index() {
        None => "its key".to_string(),
        Some(i) if covers(s, i, need) => {
            format!("covering index {}", s.indexes[i].name)
        }
        Some(i) => format!("index {}", s.indexes[i].name),
    };
    match access {
        Access::Full | Access::Walk(_) => format!("scan {who}"),
        // Chapter 19: the column copy, its columns read, and the
        // conditions tested a group at a time.
        Access::Columns(batch, vector) => {
            let mut cols: Vec<usize> = need
                .iter()
                .copied()
                .filter(|&c| c < t.columns.len())
                .collect();
            cols.sort();
            cols.dedup();
            let cols: Vec<String> =
                cols.iter().map(|&c| t.columns[c].name.clone()).collect();
            let mut out = format!(
                "scan {who} by its column copy {} ({})",
                s.copy.as_deref().unwrap_or("?"),
                cols.join(", ")
            );
            if !batch.is_empty() {
                let b: Vec<String> = batch
                    .iter()
                    .map(|(c, op, e)| {
                        let sym = match op {
                            Op::Eq => "=",
                            Op::Lt => "<",
                            Op::Le => "<=",
                            Op::Gt => ">",
                            _ => ">=",
                        };
                        format!("{} {sym} {}", names[base + c], text(e))
                    })
                    .collect();
                out.push_str(&format!(", batch filter {}", b.join(" AND ")));
            }
            if *vector {
                out.push_str(", aggregates folded per group");
            }
            out
        }
        Access::Seek(_) => {
            format!("seek {who} by its key ({})", conds.join(", "))
        }
        Access::Prefix(..) => {
            format!("search {who} by {by} ({})", conds.join(", "))
        }
        Access::Range(..) => {
            format!("range of {who} by {by} ({})", conds.join(", "))
        }
    }
}

pub fn est(rows: f64, cost: f64) -> String {
    let r = format!("{rows:.0}");
    let w = if r == "1" { "row" } else { "rows" };
    format!("est {r} {w}, cost {cost:.0}")
}

/// EXPLAIN QUERY PLAN's lines for a query's plan: one per step (and
/// one per hash table's build), then the stages after the loops.
/// Chapter 18: the walk's lines (graph.rs wrote them) go in at its step,
/// and the steps after it are numbered after them.
fn plan_lines(
    q: &Bound,
    pl: &plan::Plan,
    marks: &[Option<u32>],
    puts: &[Option<u32>],
    jts: &[JtBound],
    mut walk: Option<(usize, Vec<PlanLine>)>,
    stages: Stages,
) -> Vec<PlanLine> {
    let tables: Vec<(&Schema, &str, usize)> =
        q.tables.iter().map(|t| (&t.0, t.1.as_str(), t.2)).collect();
    let names = column_names(&tables);
    let mut need = Vec::new();
    for e in q
        .items
        .iter()
        .map(|i| &i.1)
        .chain(&q.filter)
        .chain(&q.groups)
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
    let mut lines = Vec::new();
    let filter = |tests: &[TExpr]| -> String {
        if tests.is_empty() {
            return String::new();
        }
        let t: Vec<String> =
            tests.iter().map(|e| plan::text(e, &names)).collect();
        format!(", filter {}", t.join(" AND "))
    };
    let mut extra = 0;
    for (i, st) in pl.steps.iter().enumerate() {
        let (s, called, base) = &q.tables[st.rel];
        let local: Vec<usize> = need
            .iter()
            .filter(|&&c| c >= *base && c < base + s.table.width())
            .map(|c| c - base)
            .collect();
        let n = i + 1 + extra;
        if let Some((k, wl)) = walk.as_mut()
            && *k == i
        {
            extra = wl.len().saturating_sub(1);
            lines.append(wl);
            continue;
        }
        match &st.how {
            How::Scan(a) => {
                let what = if i > 0 && uses_columns(a) {
                    "nested loop, "
                } else if i > 0 {
                    "nested loop, each time "
                } else {
                    ""
                };
                lines.push(PlanLine {
                    text: format!(
                        "{n} {what}{}{}",
                        describe(s, called, *base, a, &names, &local),
                        filter(&st.tests)
                    ),
                    est: est(st.rows, st.cost),
                    pc: marks.get(i).copied().flatten(),
                });
            }
            How::Hash {
                build,
                build_tests,
                keys,
                batches,
                build_rows,
            } => {
                let b = if *batches == 1 {
                    "1 batch".to_string()
                } else {
                    format!("{batches} batches")
                };
                lines.push(PlanLine {
                    text: format!(
                        "{n} build a hash table ({b}) from {}{}",
                        describe(s, called, *base, build, &names, &local),
                        filter(build_tests)
                    ),
                    est: est(*build_rows, 0.0).replace(", cost 0", ""),
                    pc: puts[i],
                });
                let on: Vec<String> = keys
                    .iter()
                    .map(|(b, p)| {
                        format!(
                            "{} = {}",
                            plan::text(b, &names),
                            plan::text(p, &names)
                        )
                    })
                    .collect();
                let who = if *called != s.table.name {
                    format!("{} AS {called}", s.table.name)
                } else {
                    s.table.name.clone()
                };
                lines.push(PlanLine {
                    text: format!(
                        "{n} hash join {who} on {}{}",
                        on.join(" AND "),
                        filter(&st.tests)
                    ),
                    est: est(st.rows, st.cost),
                    pc: marks.get(i).copied().flatten(),
                });
            }
        }
    }
    for (k, j) in jts.iter().enumerate() {
        let i = pl.steps.len() + k + extra;
        let called = &q.tables[j.table].1;
        let what = if i > 0 { "nested loop, " } else { "" };
        if let Some((a, z)) = j.series {
            lines.push(PlanLine {
                text: format!(
                    "{} {what}generate_series {called}: the integers {a} \
                     to {z}{}",
                    i + 1,
                    filter(&j.tests)
                ),
                est: String::new(),
                pc: marks.get(pl.steps.len() + k).copied().flatten(),
            });
            continue;
        }
        lines.push(PlanLine {
            text: format!(
                "{} {what}items of {} in {}: JSON_TABLE {called}{}",
                i + 1,
                Value::Text(j.path.clone()),
                plan::text(&j.doc, &names),
                filter(&j.tests)
            ),
            est: String::new(),
            pc: marks.get(pl.steps.len() + k).copied().flatten(),
        });
    }
    match stages.groups {
        Some(n) => lines.push(PlanLine {
            text: "then group by, in a group table".into(),
            est: {
                let r = format!("{n:.0}");
                let w = if r == "1" { "group" } else { "groups" };
                format!("est {r} {w}")
            },
            pc: None,
        }),
        None if q.grouped && !q.groups.is_empty() => {
            lines.push(PlanLine {
                text: "then group by, in a sorter".into(),
                est: String::new(),
                pc: None,
            });
        }
        None if q.grouped => lines.push(PlanLine {
            text: "then aggregate".into(),
            est: String::new(),
            pc: None,
        }),
        None => {}
    }
    match stages.top {
        Some(n) => lines.push(PlanLine {
            text: format!("then order by, the first {n} in a top-N sorter"),
            est: String::new(),
            pc: None,
        }),
        None if !q.order.is_empty() => lines.push(PlanLine {
            text: "then order by, in a sorter".into(),
            est: String::new(),
            pc: None,
        }),
        None => {}
    }
    lines
}

/// Chapter 23: what the stages after the loops use, for the plan's
/// lines: a group table and the groups it expects, a top-N sorter and
/// its N.
struct Stages {
    groups: Option<f64>,
    top: Option<u64>,
}

/// Chapter 23: N for a top-N sorter: LIMIT + OFFSET when both are
/// constants (OFFSET may be absent), the sum is at least 1 and at most
/// TOP_MAX, the query orders its rows, and the planner may.
fn top_n(q: &Bound, opts: &plan::Options) -> Option<u64> {
    let int = |e: &Option<TExpr>| match e {
        None => Some(0),
        Some(TExpr::Const(Value::Int(n), _)) if *n >= 0 => Some(*n as u64),
        Some(_) => None,
    };
    if q.order.is_empty() || q.limit.is_none() || !opts.top_n {
        return None;
    }
    let n = int(&q.limit)?.checked_add(int(&q.offset)?)?;
    (1..=platodb_vm::TOP_MAX).contains(&n).then_some(n)
}

/// Does an access seek with values of other tables' columns?
fn uses_columns(a: &Access) -> bool {
    a.exprs().iter().any(|e| {
        let mut c = Vec::new();
        e.columns(&mut c);
        !c.is_empty()
    })
}

/// Chapter 22: the table generate_series makes: one integer column,
/// named by the alias (PostgreSQL's rule for a function in FROM).
fn series_schema(alias: Option<&ast::Ident>) -> Schema {
    let name = alias.map_or("generate_series".into(), |a| a.name.clone());
    Schema {
        table: Table {
            name: name.clone(),
            columns: vec![Column {
                name,
                ty: Type::Int,
                not_null: true,
            }],
            key: Vec::new(),
            virt: Vec::new(),
            layout: Default::default(),
            rowid: false,
        },
        indexes: Vec::new(),
        stats: None,
        copy: None,
    }
}

/// Chapter 22: generate_series's loop: a counter loaded with the number
/// of rows less one, which `loop` counts down (spec 10.6 bounds it by
/// that constant), and the value, from `start` up by one per row. With
/// `stop` below `start` there is no row: a jump past the loop.
fn series_loop(
    g: &mut Gen,
    start: i64,
    stop: i64,
    value: Option<u32>,
    rest: &[TExpr],
) -> Scan {
    let mut sc = Scan {
        tc: 0,
        base: 0,
        step: None,
        top: 0,
        to_next: Vec::new(),
        to_end: Vec::new(),
        regs: Regs::default(),
        covering: None,
        group: None,
        to_group: Vec::new(),
        counted: None,
    };
    if stop < start {
        sc.to_end.push(g.op(Op::Jump, [0, 0, 0]));
    }
    let ctr = g.reg(Type::Int);
    let n = g.konst(Value::Int(stop.saturating_sub(start).max(0)));
    g.op(Op::Load, [ctr, n, 0]);
    if let Some(v) = value {
        let k = g.konst(Value::Int(start));
        g.op(Op::Load, [v, k, 0]);
    }
    sc.top = g.here();
    tests(g, &mut sc, rest);
    sc.counted = Some((ctr, value));
    sc
}

/// The table a JSON_TABLE makes (chapter 16): its columns, with no key
/// and no rows stored anywhere.
fn jt_schema(
    j: &ast::JsonTable,
    alias: Option<&ast::Ident>,
) -> Result<Schema, SqlError> {
    let mut columns: Vec<Column> = Vec::new();
    for c in &j.columns {
        if columns.iter().any(|x| x.name == c.name.name) {
            return Err(err(
                "42701",
                format!("duplicate JSON_TABLE column name: {}", c.name.name),
                c.name.pos,
            ));
        }
        let ty = match &c.kind {
            ast::JtKind::Ordinality => Type::Int,
            ast::JtKind::Value(t, _) | ast::JtKind::Exists(t, _) => {
                sql_type(t)?
            }
        };
        columns.push(Column {
            name: c.name.name.clone(),
            ty,
            not_null: false,
        });
    }
    Ok(Schema {
        table: Table {
            name: alias.map_or("json_table".into(), |a| a.name.clone()),
            columns,
            key: Vec::new(),
            virt: Vec::new(),
            layout: Default::default(),
            rowid: false,
        },
        indexes: Vec::new(),
        stats: None,
        copy: None,
    })
}
