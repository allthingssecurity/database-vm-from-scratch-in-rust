//! The planner (chapter 15): which way into each table, in which order
//! to join the tables, and by which method, chosen by estimated cost.
//!
//! Three questions, the three of Selinger et al.'s System R optimizer
//! (SIGMOD 1979):
//!
//! 1. **How many rows?** The **cardinality** of a step is the number of
//!    rows it hands on. Each condition keeps a fraction of the rows, its
//!    **selectivity**, estimated from the statistics ANALYZE keeps
//!    (`stats.rs`), or from PostgreSQL's default guesses when there are
//!    none (`DEFAULT_*`, from its `selfuncs.h`).
//! 2. **What does it cost?** The **cost model** counts what platodb's
//!    cursors do: a row in a scan is three page fetches (`next`, `key`,
//!    `value`), an index entry two, a seek one per level of the tree
//!    plus two; a pair put into a hash table, or a probe of it, one.
//! 3. **Which order?** For up to `EXHAUSTIVE` tables, every order that
//!    adds one table at a time (a left-deep plan) is weighed, by dynamic
//!    programming over the sets of tables joined so far: the best plan
//!    for a set does not depend on how the set was joined. Beyond that,
//!    a greedy search adds the cheapest next table each time.
//!
//! Chapter 18: a GRAPH_TABLE is one more relation in the join order,
//! not a loop nest that always goes innermost. Its rows are walks; its
//! estimate (`WalkEst`, made by graph.rs) is the walks from one start
//! vertex and their cost; and a join condition that gives the key of
//! the pattern's first or last vertex drives it, as an index nested
//! loop is driven by its key (`Access::Walk`).
//!
//! Every number here is computed with `+ - * /` on f64 only, never `ln`
//! or `pow`, whose results may differ in the last bit between platforms:
//! the same statistics give the same plan on every build (spec 11.9).

use crate::bind::TExpr;
use crate::query::{Access, Bounds, Schema, covers};
use crate::stats::{ColumnStats, order_key};
use platodb_format::Value;
use platodb_format::key::Dir;
use platodb_vm::op::Op;
use platodb_vm::program::Type;

/// Rows assumed for a table never analyzed.
pub const DEFAULT_ROWS: f64 = 1000.0;
/// PostgreSQL's guesses with no statistics (selfuncs.h): `col = value`,
/// `col < value`, a range with both ends, distinct values in a column.
pub const DEFAULT_EQ_SEL: f64 = 0.005;
pub const DEFAULT_INEQ_SEL: f64 = 1.0 / 3.0;
pub const DEFAULT_RANGE_SEL: f64 = 0.005;
pub const DEFAULT_DISTINCT: f64 = 200.0;
/// Bytes a value takes, when ANALYZE has not measured it.
pub const DEFAULT_WIDTH: f64 = 16.0;

/// The cost model, in page fetches (spec 13.4.3).
pub const ROW: f64 = 3.0;
/// Chapter 19: a group of a column copy (spec 5.7) costs a seek to its
/// header, and each column read a seek to its chunk; a chunk of 1,024
/// values is about a page or two, so a seek of two fetches each.
pub const GROUP: f64 = 2.0;
pub const CHUNK: f64 = 2.0;
pub const ENTRY: f64 = 2.0;
pub const HASH_PUT: f64 = 1.0;
pub const HASH_PROBE: f64 = 1.0;
/// What a method costs when it is switched off: it is chosen only when
/// nothing else can do the job (PostgreSQL's `disable_cost`).
pub const DISABLED: f64 = 1.0e10;
/// Tables up to which every join order is weighed.
pub const EXHAUSTIVE: usize = 10;

/// What the host lets the planner use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Query memory: what one hash table may hold before it spills.
    pub memory: u64,
    pub hash: bool,
    /// Nested loops that scan a whole table once per outer row.
    pub nested: bool,
    /// Nested loops that seek into a table by the outer row's values.
    pub index: bool,
    /// Chapter 19: scans of a table's column copy, where it has one.
    pub columns: bool,
    /// Chapter 23: GROUP BY in a group table (hash aggregation), when
    /// the groups it expects fit in `memory`.
    pub hash_agg: bool,
    /// Chapter 23, for tests: a group table for every GROUP BY, however
    /// many groups the planner expects.
    pub always_hash_agg: bool,
    /// Chapter 23: ORDER BY with a constant LIMIT in a top-N sorter.
    pub top_n: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            memory: platodb_vm::host::SORT_MEMORY,
            hash: true,
            nested: true,
            index: true,
            columns: true,
            hash_agg: true,
            always_hash_agg: false,
            top_n: true,
        }
    }
}

/// One table of the query: its schema, what the query calls it, and
/// the number of its first column (bind.rs numbers a join's columns
/// across its tables).
pub struct Rel<'a> {
    pub s: &'a Schema,
    pub called: String,
    pub base: usize,
    /// Chapter 18: a GRAPH_TABLE's estimate; None for a stored table.
    pub walk: Option<WalkEst>,
}

/// What the planner knows of a GRAPH_TABLE (chapter 18; graph.rs makes
/// it from the statistics of its vertex and edge tables).
#[derive(Debug, Clone, Default)]
pub struct WalkEst {
    /// Walks from one start vertex, and what making them costs.
    pub per_start: f64,
    pub cost: f64,
    /// The walks the pattern makes from the start vertices its own WHERE
    /// finds, and what finding them and walking costs.
    pub own_rows: f64,
    pub own_cost: f64,
    /// Output columns (numbered from 0) that hold the key of the
    /// pattern's first or last vertex, with the rows of that vertex's
    /// table: a value for one of them is a start.
    pub ends: Vec<(usize, f64)>,
}

impl Rel<'_> {
    pub fn rows(&self) -> f64 {
        if let Some(w) = &self.walk {
            return w.own_rows.max(1.0);
        }
        match &self.s.stats {
            Some(st) => (st.rows as f64).max(1.0),
            None => DEFAULT_ROWS,
        }
    }

    fn owns(&self, col: usize) -> bool {
        col >= self.base && col < self.base + self.s.table.width()
    }

    fn col_stats(&self, col: usize) -> Option<&ColumnStats> {
        let st = self.s.stats.as_ref()?;
        st.columns.get(col - self.base)?.as_ref()
    }

    /// Distinct values of a column: from ANALYZE; else all of them for a
    /// column that alone is the primary key or a unique index; else 200.
    fn distinct(&self, col: usize) -> f64 {
        // A walk's end: as many values as its vertex table has rows.
        if let Some(w) = &self.walk {
            let c = col - self.base;
            return match w.ends.iter().find(|e| e.0 == c) {
                Some(e) => e.1.max(1.0),
                None => DEFAULT_DISTINCT.min(self.rows()),
            };
        }
        if let Some(cs) = self.col_stats(col) {
            return (cs.distinct as f64).max(1.0);
        }
        let c = col - self.base;
        let t = &self.s.table;
        let unique = t.key == [c]
            || self.s.indexes.iter().any(|ix| {
                ix.unique && ix.columns.len() == 1 && ix.columns[0].0 == c
            });
        if unique {
            self.rows()
        } else {
            DEFAULT_DISTINCT.min(self.rows())
        }
    }

    fn width(&self, col: usize) -> f64 {
        self.col_stats(col)
            .map_or(DEFAULT_WIDTH, |cs| cs.width as f64)
    }
}

/// Chapter 23: the groups GROUP BY makes, estimated: the product of
/// the distinct values of each grouping column (200 for an expression
/// that is not a column, as PostgreSQL's estimate), at most the rows.
pub fn groups(rels: &[Rel], by: &[TExpr], rows: f64) -> f64 {
    let mut n: f64 = 1.0;
    for e in by {
        n *= match e {
            TExpr::Column(c, _) => match rels.iter().find(|r| r.owns(*c)) {
                Some(r) => r.distinct(*c),
                None => DEFAULT_DISTINCT,
            },
            _ => DEFAULT_DISTINCT,
        };
    }
    n.min(rows.max(1.0))
}

/// Chapter 23: what one group of a group table holds in memory, in
/// bytes, for the planner: its key and its saved registers, at most 16
/// bytes a value for the small ones, and the hash table's own entry.
pub fn group_bytes(regs: usize, key_width: f64) -> f64 {
    64.0 + key_width + 32.0 * regs as f64
}

/// How one step finds its table's rows.
#[derive(Debug, Clone)]
pub enum How {
    /// A nested loop: the access runs once per row of the steps before
    /// (once, for the first step).
    Scan(Access),
    /// A hash join: before any loop, the table's rows (found by `build`,
    /// kept if `build_tests` hold) go into a hash table under the build
    /// side of `keys`; each row of the steps before probes it with the
    /// probe side. `batches` is the estimate; the run decides.
    Hash {
        build: Access,
        build_tests: Vec<TExpr>,
        keys: Vec<(TExpr, TExpr)>,
        batches: u64,
        build_rows: f64,
    },
}

/// One step of a plan: a table joined to the steps before it.
#[derive(Debug, Clone)]
pub struct Step {
    pub rel: usize,
    pub how: How,
    /// Conditions tested on each row this step makes.
    pub tests: Vec<TExpr>,
    /// Estimated rows after this step, and the cost so far.
    pub rows: f64,
    pub cost: f64,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub rows: f64,
    pub cost: f64,
}

/// A condition of WHERE (or ON), with the tables it reads.
struct Conj {
    e: TExpr,
    tables: u64,
}

fn tables_of(e: &TExpr, rels: &[Rel]) -> u64 {
    let mut cols = Vec::new();
    e.columns(&mut cols);
    let mut m = 0;
    for c in cols {
        if let Some(r) = rels.iter().position(|r| r.owns(c)) {
            m |= 1 << r;
        }
    }
    m
}

fn bit(r: usize) -> u64 {
    1 << r
}

/// `col op value` with the column first: the column, the comparison as
/// seen from the column, and the other side.
pub fn col_cmp(e: &TExpr) -> Option<(usize, Op, &TExpr)> {
    let TExpr::Binary(op, a, b, _) = e else {
        return None;
    };
    let flip = match op {
        Op::Eq => Op::Eq,
        Op::Lt => Op::Gt,
        Op::Le => Op::Ge,
        Op::Gt => Op::Lt,
        Op::Ge => Op::Le,
        _ => return None,
    };
    match (&**a, &**b) {
        (TExpr::Column(c, _), other) => Some((*c, *op, other)),
        (other, TExpr::Column(c, _)) => Some((*c, flip, other)),
        _ => None,
    }
}

/// `col_cmp`, with the column on the side `mine` accepts when both
/// sides are columns (chapter 18: `u.id = g.b` drives a walk `g` as `g.b
/// = u.id` does).
fn col_cmp_of(
    e: &TExpr,
    mine: impl Fn(usize) -> bool,
) -> Option<(usize, Op, &TExpr)> {
    let r = col_cmp(e)?;
    if mine(r.0) {
        return Some(r);
    }
    match e {
        TExpr::Binary(op, a, b, _) => match (&**a, &**b) {
            (other @ TExpr::Column(..), TExpr::Column(c, _)) if mine(*c) => {
                Some((*c, flip(*op), other))
            }
            _ => Some(r),
        },
        _ => Some(r),
    }
}

/// The operator with its sides swapped.
fn flip(op: Op) -> Op {
    match op {
        Op::Lt => Op::Gt,
        Op::Le => Op::Ge,
        Op::Gt => Op::Lt,
        Op::Ge => Op::Le,
        o => o,
    }
}

/// The tree's levels above its leaves, for `rows` keys: one per hundred
/// times as many, counted without `log` (see the module comment).
fn levels(rows: f64) -> f64 {
    let (mut n, mut l) = (rows, 1.0);
    while n > 100.0 {
        n /= 100.0;
        l += 1.0;
    }
    l
}

/// The cost of one seek in a tree of `rows` keys.
pub fn seek_cost(rows: f64) -> f64 {
    2.0 + levels(rows)
}

/// Selectivity of `col = v` (v None: a value known only at run time).
fn eq_sel(rel: &Rel, col: usize, v: Option<&Value>) -> f64 {
    let rows = rel.rows();
    let Some(cs) = rel.col_stats(col) else {
        // No statistics: a unique column has one row per value; for any
        // other, PostgreSQL's guess, 1 in 200.
        return 1.0 / rel.distinct(col);
    };
    let nonnull = (rows - cs.nulls as f64).max(0.0);
    let Some(v) = v else {
        return nonnull / rows / (cs.distinct as f64).max(1.0);
    };
    if *v == Value::Null {
        return 0.0;
    }
    if let Some((_, n)) = cs.common.iter().find(|c| c.0 == *v) {
        return *n as f64 / rows;
    }
    // The other values share the rows the common ones leave.
    let common: f64 = cs.common.iter().map(|c| c.1 as f64).sum();
    let others = cs.distinct as f64 - cs.common.len() as f64;
    if others < 1.0 {
        return 0.0;
    }
    (nonnull - common).max(0.0) / others / rows
}

/// A value as a number, to place it inside a histogram bucket.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) | Value::Timestamp(i) => Some(*i as f64),
        Value::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// The fraction of a column's non-NULL, non-common values below `v`,
/// from its histogram; None without one.
fn below(cs: &ColumnStats, v: &Value) -> Option<f64> {
    let h = &cs.histogram;
    if h.len() < 2 {
        return None;
    }
    let k = order_key(v);
    if k <= order_key(&h[0]) {
        return Some(0.0);
    }
    let last = h.len() - 1;
    if k > order_key(&h[last]) {
        return Some(1.0);
    }
    let mut i = 0;
    while i + 1 < last && order_key(&h[i + 1]) < k {
        i += 1;
    }
    // Inside bucket i: by interpolation for numbers, else halfway.
    let frac = match (number(&h[i]), number(&h[i + 1]), number(v)) {
        (Some(lo), Some(hi), Some(x)) if hi > lo => {
            ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
        }
        _ => 0.5,
    };
    Some((i as f64 + frac) / last as f64)
}

/// Selectivity of `col < v` (or `<=` with `eq`): the histogram's share
/// of the other values, plus the common values below.
fn lt_sel(rel: &Rel, col: usize, v: &Value, eq: bool) -> f64 {
    let Some(cs) = rel.col_stats(col) else {
        return DEFAULT_INEQ_SEL;
    };
    let rows = rel.rows();
    let k = order_key(v);
    let common: f64 = cs.common.iter().map(|c| c.1 as f64).sum();
    let rest = (rows - cs.nulls as f64 - common).max(0.0);
    let mut n = 0.0;
    for (cv, cn) in &cs.common {
        let ck = order_key(cv);
        if ck < k || (eq && ck == k) {
            n += *cn as f64;
        }
    }
    if let Some(f) = below(cs, v) {
        n += f * rest;
    }
    if eq && !cs.common.iter().any(|c| c.0 == *v) {
        n += eq_sel(rel, col, Some(v)) * rows;
    }
    (n / rows).clamp(0.0, 1.0)
}

fn null_frac(rel: &Rel, col: usize) -> f64 {
    match rel.col_stats(col) {
        Some(cs) => cs.nulls as f64 / rel.rows(),
        None => DEFAULT_EQ_SEL,
    }
}

/// The selectivity of one condition.
fn sel(e: &TExpr, rels: &[Rel]) -> f64 {
    let rel_of = |c: usize| rels.iter().find(|r| r.owns(c));
    let s = match e {
        TExpr::Const(Value::Bool(true), _) => 1.0,
        TExpr::Const(..) => 0.0,
        TExpr::Binary(Op::And, a, b, _) => sel(a, rels) * sel(b, rels),
        TExpr::Binary(Op::Or, a, b, _) => {
            let (x, y) = (sel(a, rels), sel(b, rels));
            x + y - x * y
        }
        TExpr::Unary(Op::Not, a, _) => 1.0 - sel(a, rels),
        TExpr::IsNull(a, not) => {
            let f = match &**a {
                TExpr::Column(c, _) => {
                    rel_of(*c).map_or(DEFAULT_EQ_SEL, |r| null_frac(r, *c))
                }
                _ => DEFAULT_EQ_SEL,
            };
            if *not { 1.0 - f } else { f }
        }
        TExpr::Binary(Op::Ne, a, b, t) => {
            1.0 - sel(&TExpr::Binary(Op::Eq, a.clone(), b.clone(), *t), rels)
        }
        TExpr::Binary(Op::Eq, a, b, _) => match (&**a, &**b) {
            (TExpr::Column(x, _), TExpr::Column(y, _)) => {
                match (rel_of(*x), rel_of(*y)) {
                    // A join: 1 / the larger number of distinct values,
                    // Selinger's rule for column1 = column2.
                    (Some(rx), Some(ry)) => {
                        1.0 / rx.distinct(*x).max(ry.distinct(*y))
                    }
                    _ => DEFAULT_EQ_SEL,
                }
            }
            _ => match col_cmp(e) {
                Some((c, _, other)) => {
                    let r = rel_of(c).expect("a column of the query");
                    match other {
                        TExpr::Const(v, _) => eq_sel(r, c, Some(v)),
                        o if tables_of(o, rels)
                            & tables_of(&TExpr::Column(c, Type::Int), rels)
                            == 0 =>
                        {
                            eq_sel(r, c, None)
                        }
                        _ => DEFAULT_EQ_SEL,
                    }
                }
                None => DEFAULT_EQ_SEL,
            },
        },
        TExpr::Binary(Op::Lt | Op::Le | Op::Gt | Op::Ge, ..) => {
            match col_cmp(e) {
                Some((c, op, TExpr::Const(v, _))) if *v != Value::Null => {
                    let r = rel_of(c).expect("a column of the query");
                    let nn = 1.0 - null_frac(r, c);
                    match op {
                        Op::Lt => lt_sel(r, c, v, false),
                        Op::Le => lt_sel(r, c, v, true),
                        Op::Gt => (nn - lt_sel(r, c, v, true)).max(0.0),
                        _ => (nn - lt_sel(r, c, v, false)).max(0.0),
                    }
                }
                Some((_, _, TExpr::Const(..))) => 0.0,
                _ => DEFAULT_INEQ_SEL,
            }
        }
        TExpr::Binary(Op::Like, ..) => DEFAULT_EQ_SEL,
        TExpr::Column(..) => 0.5,
        _ => DEFAULT_EQ_SEL,
    };
    s.clamp(0.0, 1.0)
}

/// The selectivity of conditions that must all hold. A lower and an
/// upper bound on one column are one range, not two independent
/// conditions: `x >= a AND x <= b` keeps sel(x >= a) + sel(x <= b) - 1
/// of the rows (PostgreSQL's clauselist_selectivity does the same).
fn all_sel(es: &[&TExpr], rels: &[Rel]) -> f64 {
    let mut s = 1.0;
    let mut lower: Vec<(usize, f64)> = Vec::new();
    let mut upper: Vec<(usize, f64)> = Vec::new();
    for e in es {
        match col_cmp(e) {
            Some((
                c,
                op @ (Op::Lt | Op::Le | Op::Gt | Op::Ge),
                TExpr::Const(..),
            )) => {
                let x = sel(e, rels);
                if matches!(op, Op::Gt | Op::Ge) {
                    lower.push((c, x));
                } else {
                    upper.push((c, x));
                }
            }
            _ => s *= sel(e, rels),
        }
    }
    for (c, lo) in &lower {
        match upper.iter().position(|u| u.0 == *c) {
            Some(j) => {
                let hi = upper.remove(j).1;
                let both = lo + hi - 1.0;
                let r = rels.iter().find(|r| r.owns(*c)).expect("a column");
                s *= if r.col_stats(*c).is_none() {
                    DEFAULT_RANGE_SEL
                } else {
                    both.max(0.0)
                };
            }
            None => s *= lo,
        }
    }
    for (_, hi) in upper {
        s *= hi;
    }
    s
}

/// The columns of a key, each with its direction.
type KeyCols = Vec<(usize, Dir)>;

/// One way into a table: the access, the conditions it makes true by
/// itself (so they need no test), and its cost and rows per run.
struct Path {
    access: Access,
    used: Vec<usize>,
    cost: f64,
}

/// The ways into table `r` when the tables in `outer` are already
/// joined (their columns are in registers), cheapest first.
fn paths(
    rels: &[Rel],
    r: usize,
    outer: u64,
    conjs: &[Conj],
    need: &[usize],
) -> Vec<Path> {
    let rel = &rels[r];
    let t = &rel.s.table;
    let rows = rel.rows();
    let mut eqs: Vec<(usize, usize, TExpr)> = Vec::new(); // (col, conj, value)
    let mut ranges: Vec<(usize, usize, Op, TExpr)> = Vec::new();
    for (i, c) in conjs.iter().enumerate() {
        if c.tables & bit(r) == 0 || c.tables & !(outer | bit(r)) != 0 {
            continue;
        }
        // Chapter 18: a walk's column may stand on either side; tables
        // keep chapter 15's rule (the column on the left), and the plans
        // printed in chapters 15 to 17 with it.
        let walk = rel.walk.is_some();
        let Some((col, op, other)) = col_cmp_of(&c.e, |c| !walk || rel.owns(c))
        else {
            continue;
        };
        if !rel.owns(col) || tables_of(other, rels) & bit(r) != 0 {
            continue;
        }
        if other.ty() != t.ty(col - rel.base) {
            continue;
        }
        if op == Op::Eq {
            eqs.push((col - rel.base, i, other.clone()));
        } else {
            ranges.push((col - rel.base, i, op, other.clone()));
        }
    }
    // Chapter 18: a walk, driven by a value for one of its ends, or
    // from its own start vertices.
    if let Some(w) = &rel.walk {
        let mut out = Vec::new();
        let drive = eqs
            .iter()
            .find_map(|e| w.ends.iter().find(|x| x.0 == e.0).map(|x| (e, x.1)));
        if let Some(((c, i, v), vertices)) = drive {
            out.push(Path {
                access: Access::Walk(Some((*c, Box::new(v.clone())))),
                used: vec![*i],
                cost: seek_cost(vertices) + w.cost,
            });
        }
        out.push(Path {
            access: Access::Walk(None),
            used: Vec::new(),
            cost: w.own_cost,
        });
        out.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        return out;
    }
    let local_need: Vec<usize> = need
        .iter()
        .filter(|&&c| rel.owns(c))
        .map(|&c| c - rel.base)
        .collect();
    let sel_of = |used: &[usize]| {
        let es: Vec<&TExpr> = used.iter().map(|&i| &conjs[i].e).collect();
        all_sel(&es, rels)
    };
    let mut out = Vec::new();
    // The whole primary key by `=`: one seek (chapter 13).
    let key_eqs: Vec<Option<&(usize, usize, TExpr)>> = t
        .key
        .iter()
        .map(|k| eqs.iter().find(|e| e.0 == *k))
        .collect();
    if key_eqs.iter().all(Option::is_some) {
        let parts = key_eqs.iter().map(|e| e.unwrap().2.clone()).collect();
        let used = key_eqs.iter().map(|e| e.unwrap().1).collect();
        out.push(Path {
            access: Access::Seek(parts),
            used,
            cost: seek_cost(rows),
        });
    }
    // A prefix of a key by `=`, then perhaps a range on the next column:
    // the primary key first, then the indexes, covering ones first, by
    // name (chapter 14's order, for equal costs).
    let mut keys: Vec<(Option<usize>, KeyCols)> =
        vec![(None, t.key.iter().map(|&k| (k, Dir::Asc)).collect())];
    let mut order: Vec<usize> = (0..rel.s.indexes.len()).collect();
    order.sort_by_key(|&i| {
        (
            !covers(rel.s, i, &local_need),
            rel.s.indexes[i].name.clone(),
        )
    });
    for i in order {
        keys.push((Some(i), rel.s.indexes[i].columns.clone()));
    }
    for (which, cols) in keys {
        let mut parts = Vec::new();
        let mut used = Vec::new();
        for &(c, _) in &cols {
            if t.ty(c) == Type::Float {
                break;
            }
            match eqs.iter().find(|e| e.0 == c) {
                Some(e) => {
                    parts.push(e.2.clone());
                    used.push(e.1);
                }
                None => break,
            }
        }
        if which.is_none() && parts.len() == t.key.len() {
            continue;
        }
        let mut bounds = Bounds::default();
        let mut range_used = Vec::new();
        if let Some(&(c, d)) = cols.get(parts.len())
            && d == Dir::Asc
            && t.ty(c) != Type::Float
        {
            for (rc, i, op, v) in &ranges {
                if *rc != c {
                    continue;
                }
                match op {
                    Op::Gt | Op::Ge if bounds.lo.is_none() => {
                        bounds.lo = Some((v.clone(), *op == Op::Ge));
                        range_used.push(*i);
                    }
                    Op::Lt | Op::Le if bounds.hi.is_none() => {
                        bounds.hi = Some((v.clone(), *op == Op::Le));
                        range_used.push(*i);
                    }
                    _ => {}
                }
            }
        }
        if parts.is_empty() && bounds.lo.is_none() && bounds.hi.is_none() {
            continue;
        }
        let mut all = used.clone();
        all.extend(&range_used);
        let matched = (rows * sel_of(&all)).max(1.0);
        let per_row = match which {
            None => ROW,
            Some(i) if covers(rel.s, i, &local_need) => ENTRY,
            Some(_) => ENTRY + seek_cost(rows) + 1.0,
        };
        // `>` starts at the bound's first entry: the test stays, to
        // skip the entries equal to it. The other bounds need no test.
        let mut consumed = used;
        for &i in &range_used {
            let strict_lo =
                matches!(col_cmp(&conjs[i].e), Some((_, Op::Gt, _)));
            if !strict_lo {
                consumed.push(i);
            }
        }
        let access = if bounds.lo.is_none() && bounds.hi.is_none() {
            Access::Prefix(which, parts)
        } else {
            Access::Range(which, parts, Box::new(bounds))
        };
        out.push(Path {
            access,
            used: consumed,
            cost: seek_cost(rows) + matched * per_row,
        });
    }
    out.push(Path {
        access: Access::Full,
        used: Vec::new(),
        cost: rows * ROW,
    });
    // Cheapest first; a stable sort keeps the order above on a tie.
    out.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    out
}

/// Does an access read values of the tables before it (an index
/// nested loop), or only constants and parameters?
fn uses_outer(a: &Access, rels: &[Rel]) -> bool {
    let reads = |e: &TExpr| tables_of(e, rels) != 0;
    match a {
        Access::Full | Access::Walk(None) | Access::Columns(..) => false,
        Access::Walk(Some((_, e))) => reads(e),
        Access::Seek(p) | Access::Prefix(_, p) => p.iter().any(reads),
        Access::Range(_, p, b) => {
            p.iter().any(reads)
                || b.lo.as_ref().is_some_and(|x| reads(&x.0))
                || b.hi.as_ref().is_some_and(|x| reads(&x.0))
        }
    }
}

/// A plan for a set of tables, built one table at a time.
#[derive(Clone)]
struct Partial {
    steps: Vec<Step>,
    /// Conditions not yet placed in a step.
    applied: Vec<bool>,
    rows: f64,
    cost: f64,
    /// The cost of the loops alone: what a hash join that spills runs
    /// again for each batch.
    loops: f64,
}

/// Plans a query over `rels` with the conditions of its WHERE (and ON)
/// clauses. `need` is every column the query reads.
pub fn plan(
    rels: &[Rel],
    filter: Vec<TExpr>,
    need: &[usize],
    opts: &Options,
) -> Plan {
    let conjs: Vec<Conj> = filter
        .into_iter()
        .map(|e| Conj {
            tables: tables_of(&e, rels),
            e,
        })
        .collect();
    let n = rels.len();
    // Each table's rows after its own conditions: these do not depend on
    // the order, so every order agrees on a set's rows.
    let local: Vec<f64> = (0..n)
        .map(|r| {
            let es: Vec<&TExpr> = conjs
                .iter()
                .filter(|c| c.tables & !bit(r) == 0)
                .map(|c| &c.e)
                .collect();
            rels[r].rows() * all_sel(&es, rels)
        })
        .collect();
    let start = |r: usize| -> Partial {
        let mut p = Partial {
            steps: Vec::new(),
            applied: vec![false; conjs.len()],
            rows: 1.0,
            cost: 0.0,
            loops: 0.0,
        };
        extend(&mut p, rels, r, &conjs, &local, need, opts, false);
        p
    };
    let all: u64 = if n == 64 { u64::MAX } else { (1 << n) - 1 };
    let best = if n <= EXHAUSTIVE {
        let mut best: Vec<Option<Partial>> = vec![None; 1 << n];
        for r in 0..n {
            best[bit(r) as usize] = Some(start(r));
        }
        for m in 1..=all {
            let Some(p) = best[m as usize].clone() else {
                continue;
            };
            for (r, q) in successors(&p, m, rels, &conjs, &local, need, opts) {
                let to = (m | bit(r)) as usize;
                if best[to].as_ref().is_none_or(|b| q.cost < b.cost) {
                    best[to] = Some(q);
                }
            }
        }
        best[all as usize].take().expect("a plan for every table")
    } else {
        // Greedy: the cheapest table to start, then the cheapest next.
        let mut p = (0..n)
            .map(start)
            .min_by(|a, b| a.cost.total_cmp(&b.cost))
            .expect("at least one table");
        let mut m = bit(p.steps[0].rel);
        while m != all {
            let (r, q) = successors(&p, m, rels, &conjs, &local, need, opts)
                .into_iter()
                .min_by(|a, b| a.1.cost.total_cmp(&b.1.cost))
                .expect("a next table");
            m |= bit(r);
            p = q;
        }
        p
    };
    Plan {
        rows: best.rows,
        cost: best.cost,
        steps: best.steps,
    }
}

/// The plans one table longer than `p` (whose tables are `m`): only
/// tables a condition joins to `m`, unless there are none (then a cross
/// product), as PostgreSQL does.
#[allow(clippy::too_many_arguments)]
fn successors(
    p: &Partial,
    m: u64,
    rels: &[Rel],
    conjs: &[Conj],
    local: &[f64],
    need: &[usize],
    opts: &Options,
) -> Vec<(usize, Partial)> {
    let n = rels.len();
    let joined = |r: usize| {
        conjs
            .iter()
            .any(|c| c.tables & bit(r) != 0 && c.tables & m != 0)
    };
    let free: Vec<usize> = (0..n).filter(|&r| m & bit(r) == 0).collect();
    let linked: Vec<usize> =
        free.iter().copied().filter(|&r| joined(r)).collect();
    let next = if linked.is_empty() { free } else { linked };
    next.into_iter()
        .map(|r| {
            let mut q = p.clone();
            extend(&mut q, rels, r, conjs, local, need, opts, true);
            (r, q)
        })
        .collect()
}

/// Adds table `r` to `p` by the cheapest method.
#[allow(clippy::too_many_arguments)]
fn extend(
    p: &mut Partial,
    rels: &[Rel],
    r: usize,
    conjs: &[Conj],
    local: &[f64],
    need: &[usize],
    opts: &Options,
    joining: bool,
) {
    let m: u64 = p.steps.iter().map(|s| bit(s.rel)).sum();
    // The conditions this step can test: all their tables are joined.
    let here: Vec<usize> = (0..conjs.len())
        .filter(|&i| !p.applied[i] && conjs[i].tables & !(m | bit(r)) == 0)
        .collect();
    let joins: Vec<&TExpr> = here
        .iter()
        .filter(|&&i| conjs[i].tables & m != 0)
        .map(|&i| &conjs[i].e)
        .collect();
    let rows = (p.rows * local[r] * all_sel(&joins, rels)).max(1.0);
    // A nested loop by the cheapest access.
    let mut best: Option<(f64, How, Vec<usize>)> = None;
    for path in paths(rels, r, m, conjs, need) {
        let outer = uses_outer(&path.access, rels);
        let off = joining
            && match (&path.access, outer) {
                (Access::Full | Access::Walk(None), _) => !opts.nested,
                (_, true) => !opts.index,
                _ => false,
            };
        let each = path.cost + if off { DISABLED } else { 0.0 };
        let cost = p.rows * each;
        if best.as_ref().is_none_or(|b| cost < b.0) {
            best = Some((cost, How::Scan(path.access), path.used));
        }
    }
    let (mut cost, mut how, mut used) = best.expect("a full scan at least");
    let mut rerun = 0.0;
    // A hash join, on the conditions `build side = probe side`; never
    // with a walk as the hash table's side (chapter 18).
    if joining && rels[r].walk.is_none() {
        let keys: Vec<(usize, TExpr, TExpr)> = here
            .iter()
            .filter_map(|&i| {
                let TExpr::Binary(Op::Eq, a, b, _) = &conjs[i].e else {
                    return None;
                };
                let (ta, tb) = (tables_of(a, rels), tables_of(b, rels));
                if a.ty() != b.ty() || a.ty() == Type::Float {
                    return None;
                }
                if ta == bit(r) && tb != 0 && tb & !m == 0 {
                    Some((i, (**a).clone(), (**b).clone()))
                } else if tb == bit(r) && ta != 0 && ta & !m == 0 {
                    Some((i, (**b).clone(), (**a).clone()))
                } else {
                    None
                }
            })
            .collect();
        if !keys.is_empty() {
            let alone: Vec<usize> = (0..conjs.len())
                .filter(|&i| conjs[i].tables == bit(r))
                .collect();
            let build = paths(rels, r, 0, conjs, need).remove(0);
            let build_rows = local[r].max(1.0);
            let ks: Vec<&TExpr> = keys.iter().map(|k| &conjs[k.0].e).collect();
            let per_probe = (build_rows * all_sel(&ks, rels)).max(0.0);
            let rel = &rels[r];
            let width: f64 = need
                .iter()
                .filter(|&&c| rel.owns(c))
                .map(|&c| rel.width(c) + 1.0)
                .sum::<f64>()
                + 9.0 * keys.len() as f64
                + platodb_vm::PAIR_COST as f64;
            let bytes = build_rows * width;
            let mut batches = 1u64;
            while bytes > opts.memory as f64 * batches as f64
                && batches < platodb_vm::MAX_BATCHES as u64
            {
                batches *= 2;
            }
            let b = batches as f64;
            // Written and read once each, the batches beyond the first.
            let spill = 2.0 * (bytes * (b - 1.0) / b / 4096.0);
            let build_cost = build.cost + build_rows * HASH_PUT + spill;
            let probe = p.rows * (HASH_PROBE + per_probe);
            let off = if opts.hash { 0.0 } else { DISABLED };
            let hc = (b - 1.0) * p.loops + build_cost + probe + off;
            if hc < cost {
                cost = hc;
                rerun = (b - 1.0) * p.loops;
                let build_tests = alone
                    .iter()
                    .filter(|i| !build.used.contains(i))
                    .map(|&i| conjs[i].e.clone())
                    .collect();
                used = alone;
                used.extend(keys.iter().map(|k| k.0));
                how = How::Hash {
                    build: build.access,
                    build_tests,
                    keys: keys.into_iter().map(|k| (k.1, k.2)).collect(),
                    batches,
                    build_rows,
                };
            }
        }
    }
    let tests: Vec<TExpr> = here
        .iter()
        .filter(|i| !used.contains(i))
        .map(|&i| conjs[i].e.clone())
        .collect();
    for &i in &here {
        p.applied[i] = true;
    }
    p.cost += cost;
    p.loops = match &how {
        How::Hash { batches, .. } => p.loops * *batches as f64 + (cost - rerun),
        How::Scan(_) => p.loops + cost,
    };
    p.rows = rows;
    p.steps.push(Step {
        rel: r,
        how,
        tests,
        rows,
        cost: p.cost,
    });
}

/// Chapter 19: the cost of a scan of a column copy reading `cols`
/// columns of a table of `rows` rows.
pub fn columns_cost(rows: f64, cols: usize) -> f64 {
    let groups = ((rows / 1024.0) + 0.999).floor().max(1.0);
    groups * (GROUP + cols as f64 * CHUNK)
}

/// The best access to one table, for UPDATE, DELETE and a single-table
/// SELECT: chapter 14's `choose`, now by cost.
pub fn access(
    s: &Schema,
    filter: Vec<TExpr>,
    need: &[usize],
) -> (Access, Vec<TExpr>) {
    let step = single(s, filter, need);
    match step.how {
        How::Scan(a) => (a, step.tests),
        How::Hash { .. } => unreachable!("one table has no join"),
    }
}

/// The plan's one step for one table, with its estimates.
pub fn single(s: &Schema, filter: Vec<TExpr>, need: &[usize]) -> Step {
    let rels = [Rel {
        s,
        called: s.table.name.clone(),
        base: 0,
        walk: None,
    }];
    let p = plan(&rels, filter, need, &Options::default());
    p.steps.into_iter().next().expect("one step")
}

/// An expression as SQL text, its columns named as the query calls
/// them (`u.city`): for EXPLAIN QUERY PLAN.
pub fn text(e: &TExpr, names: &[String]) -> String {
    let wrap = |x: &TExpr| match x {
        TExpr::Binary(..) | TExpr::Distinct(..) | TExpr::IsNull(..) => {
            format!("({})", text(x, names))
        }
        _ => text(x, names),
    };
    match e {
        TExpr::Const(v, _) => v.to_string(),
        TExpr::Param(n, _) => format!("${}", n + 1),
        TExpr::Column(c, _) => {
            names.get(*c).cloned().unwrap_or(format!("#{c}"))
        }
        TExpr::Unary(Op::Not, a, _) => format!("NOT {}", wrap(a)),
        TExpr::Unary(Op::Neg, a, _) => format!("-{}", wrap(a)),
        TExpr::Unary(op, a, _) => format!("{}({})", op.name(), text(a, names)),
        TExpr::Binary(op, a, b, _) => {
            let sym = match op {
                Op::Eq => "=",
                Op::Ne => "<>",
                Op::Lt => "<",
                Op::Le => "<=",
                Op::Gt => ">",
                Op::Ge => ">=",
                Op::Add => "+",
                Op::Sub => "-",
                Op::Mul => "*",
                Op::Div => "/",
                Op::Rem => "%",
                Op::And => "AND",
                Op::Or => "OR",
                Op::Concat => "||",
                Op::Like => "LIKE",
                o => o.name(),
            };
            format!("{} {sym} {}", wrap(a), wrap(b))
        }
        TExpr::Distinct(a, b, not) => {
            let n = if *not { "NOT " } else { "" };
            format!("{} IS {n}DISTINCT FROM {}", wrap(a), wrap(b))
        }
        TExpr::IsNull(a, not) => {
            let n = if *not { "NOT " } else { "" };
            format!("{} IS {n}NULL", wrap(a))
        }
        TExpr::Cast(a, t) => {
            format!("CAST({} AS {})", text(a, names), t.name())
        }
        TExpr::Now => "now()".into(),
        TExpr::Agg(i, _) => format!("agg{i}"),
        TExpr::Group(i, _) => format!("group{i}"),
        TExpr::Json(j) => {
            let f = match j.func {
                crate::ast::JsonFunc::Value => "JSON_VALUE",
                crate::ast::JsonFunc::Query => "JSON_QUERY",
                crate::ast::JsonFunc::Exists => "JSON_EXISTS",
            };
            let p = Value::Text(j.path.clone());
            let mut s = format!("{f}({}, {p}", text(&j.doc, names));
            let default = match j.func {
                crate::ast::JsonFunc::Value => Type::Text,
                crate::ast::JsonFunc::Query => Type::Json,
                crate::ast::JsonFunc::Exists => Type::Bool,
            };
            if j.ty != default {
                s.push_str(&format!(" RETURNING {}", j.ty.name()));
            }
            if let Some(e) = &j.on_empty {
                s.push_str(&format!(" DEFAULT {} ON EMPTY", text(e, names)));
            }
            match &j.on_error {
                crate::bind::OnError::Error => s.push_str(" ERROR ON ERROR"),
                crate::bind::OnError::Value(e)
                    if j.func != crate::ast::JsonFunc::Exists =>
                {
                    s.push_str(&format!(" DEFAULT {} ON ERROR", text(e, names)))
                }
                _ => {}
            }
            s.push(')');
            s
        }
    }
}
