//! Statistics (chapter 15): what `ANALYZE` learns about a table's data,
//! kept in a table of its own, `platodb_stat`, as SQLite keeps its
//! `sqlite_stat1`. One row per column: how many rows the table has, how
//! many of them are NULL in this column, how many distinct values there
//! are, their average width in bytes, the most common values with their
//! counts, and a histogram of the rest. These are the columns of
//! PostgreSQL's `pg_stats` (`null_frac`, `n_distinct`, `avg_width`,
//! `most_common_vals`, `most_common_freqs`, `histogram_bounds`), kept
//! as counts rather than fractions so that every build prints the same.
//!
//! Chapter 16: a path index's `JSON_VALUE` is a column too (a virtual
//! one), and ANALYZE gathers its statistics, under its text as the
//! column name, as PostgreSQL gathers them for an index's expressions.
//! A document column keeps its counts but no values: whole documents
//! are not what a WHERE clause compares.
//!
//! ANALYZE reads every row. PostgreSQL reads a sample of 300 times its
//! statistics target (30,000 rows by default); for the tables of this
//! book, every row is cheap, and the numbers never depend on chance.

use crate::table::Table;
use platodb_format::{Value, key};
use std::collections::HashMap;

/// The table that holds the statistics, and its definition.
pub const STAT_TABLE: &str = "platodb_stat";
pub const STAT_DEF: &str = "CREATE TABLE platodb_stat (tbl text, col text, \
    rows int, nulls int, distinct_values int, width int, \
    common_values text, common_counts text, histogram text, \
    PRIMARY KEY (tbl, col))";

/// At most this many most common values, and histogram buckets, per
/// column. PostgreSQL keeps up to 100 of each (its statistics target).
pub const MAX_COMMON: usize = 10;
pub const BUCKETS: usize = 10;

/// What ANALYZE found in one column.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnStats {
    pub nulls: u64,
    pub distinct: u64,
    /// Average bytes of a value in a key, NULLs not counted.
    pub width: u64,
    /// The most common values and how many rows hold each, most common
    /// first.
    pub common: Vec<(Value, u64)>,
    /// Bounds of buckets that each hold about the same number of the
    /// other values, in order: up to BUCKETS + 1 of them, or none.
    pub histogram: Vec<Value>,
}

/// What ANALYZE found in a table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableStats {
    pub rows: u64,
    /// By the table's column number.
    pub columns: Vec<Option<ColumnStats>>,
}

/// The statistics of a table whose rows are `rows` (each in table column
/// order), as rows of `platodb_stat`, one per column, in column order.
pub fn analyze(t: &Table, rows: &[Vec<Value>]) -> Vec<Vec<Value>> {
    let n = rows.len() as u64;
    let mut out = Vec::new();
    let paths: Vec<Option<platodb_vm::jsonpath::Path>> = t
        .virt
        .iter()
        .map(|v| platodb_vm::jsonpath::Path::parse(&v.path).ok())
        .collect();
    for c in 0..t.width() {
        // Values by their key bytes: the key encoding sorts as the
        // values do (spec 3.2), so the map's keys, sorted, are the
        // values in order.
        let mut counts: HashMap<Vec<u8>, (Value, u64)> = HashMap::new();
        let (mut nulls, mut bytes) = (0u64, 0u64);
        for r in rows {
            let stored = r.get(t.stored_of(c)).cloned();
            let v = match (t.virtual_of(c), stored) {
                (_, None) => Value::Null,
                (None, Some(v)) => v,
                (Some(x), Some(doc)) => match &paths[c - t.columns.len()] {
                    Some(p) => platodb_vm::json_value(&doc, p, x.ty),
                    None => Value::Null,
                },
            };
            if v == Value::Null {
                nulls += 1;
                continue;
            }
            let k = key::encode(std::slice::from_ref(&v));
            bytes += k.len() as u64;
            counts.entry(k).or_insert((v, 0)).1 += 1;
        }
        let mut s = summarize(counts, nulls, bytes);
        if t.ty(c) == platodb_vm::program::Type::Json {
            s.common.clear();
            s.histogram.clear();
        }
        out.push(vec![
            Value::Text(t.name.clone()),
            Value::Text(t.col_name(c)),
            Value::Int(n as i64),
            Value::Int(s.nulls as i64),
            Value::Int(s.distinct as i64),
            Value::Int(s.width as i64),
            Value::Text(list(s.common.iter().map(|c| &c.0))),
            Value::Text(
                s.common
                    .iter()
                    .map(|c| c.1.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            Value::Text(list(s.histogram.iter())),
        ]);
    }
    out
}

/// One column's statistics from its values' counts.
fn summarize(
    counts: HashMap<Vec<u8>, (Value, u64)>,
    nulls: u64,
    bytes: u64,
) -> ColumnStats {
    let mut vals: Vec<(Vec<u8>, Value, u64)> =
        counts.into_iter().map(|(k, (v, n))| (k, v, n)).collect();
    // Sorted by key bytes: a total order, so no hash order leaks out.
    vals.sort_by(|a, b| a.0.cmp(&b.0));
    let distinct = vals.len() as u64;
    let nonnull: u64 = vals.iter().map(|v| v.2).sum();
    let width = bytes.checked_div(nonnull).unwrap_or(0);
    // A value is common if it is held by more than one row and by more
    // than 1.25 times the average row count per value (the rule of
    // PostgreSQL's analyze.c up to version 10): 4n > 5 * nonnull /
    // distinct.
    let mut common: Vec<(Vec<u8>, Value, u64)> = vals
        .iter()
        .filter(|v| v.2 > 1 && 4 * v.2 * distinct > 5 * nonnull)
        .cloned()
        .collect();
    common.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    common.truncate(MAX_COMMON);
    let rest: Vec<&(Vec<u8>, Value, u64)> = vals
        .iter()
        .filter(|v| !common.iter().any(|c| c.0 == v.0))
        .collect();
    // Equal-depth buckets over the other values, each counted as often
    // as rows hold it: with b buckets, bound i is the value at position
    // i * (m-1) / b. No more buckets than values, so that a small table
    // has no bound twice (PostgreSQL does the same).
    let mut histogram = Vec::new();
    let m: u64 = rest.iter().map(|v| v.2).sum();
    if rest.len() >= 2 {
        let b = (BUCKETS as u64).min(rest.len() as u64 - 1);
        let (mut j, mut seen) = (0usize, rest[0].2);
        for i in 0..=b {
            let at = i * (m - 1) / b;
            while seen <= at {
                j += 1;
                seen += rest[j].2;
            }
            histogram.push(rest[j].1.clone());
        }
    }
    ColumnStats {
        nulls,
        distinct,
        width,
        common: common.into_iter().map(|c| (c.1, c.2)).collect(),
        histogram,
    }
}

/// Values as one line of text: each as platodb prints it, comma
/// separated (`'Pune', 'Cork'`); `values` reads it back.
fn list<'a>(vs: impl Iterator<Item = &'a Value>) -> String {
    vs.map(|v| v.to_string()).collect::<Vec<_>>().join(", ")
}

/// The values of a `list`: commas inside quotes are part of a value.
pub fn values(s: &str) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in s.chars() {
        match ch {
            '\'' => {
                quoted = !quoted;
                cur.push(ch);
            }
            ',' if !quoted => {
                out.push(
                    platodb_format::literal::parse_value(cur.trim()).ok()?,
                );
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(platodb_format::literal::parse_value(cur.trim()).ok()?);
    }
    Some(out)
}

/// A table's statistics from its rows of `platodb_stat` (in that
/// table's column order). Rows of columns the table no longer has are
/// skipped; a row that does not read back is treated as missing.
pub fn read(t: &Table, stat_rows: &[Vec<Value>]) -> Option<TableStats> {
    let mut ts = TableStats {
        rows: 0,
        columns: vec![None; t.width()],
    };
    let mut any = false;
    for r in stat_rows {
        let text = |i: usize| match r.get(i) {
            Some(Value::Text(s)) => Some(s.as_str()),
            _ => None,
        };
        let int = |i: usize| match r.get(i) {
            Some(Value::Int(n)) if *n >= 0 => Some(*n as u64),
            _ => None,
        };
        let Some(c) = text(1)
            .and_then(|n| (0..t.width()).position(|c| t.col_name(c) == n))
        else {
            continue;
        };
        let parsed = (|| {
            let vals = values(text(6)?)?;
            let counts: Vec<u64> = text(7)?
                .split(',')
                .filter(|x| !x.trim().is_empty())
                .map(|x| x.trim().parse().ok())
                .collect::<Option<_>>()?;
            if vals.len() != counts.len() {
                return None;
            }
            Some((
                int(2)?,
                ColumnStats {
                    nulls: int(3)?,
                    distinct: int(4)?,
                    width: int(5)?,
                    common: vals.into_iter().zip(counts).collect(),
                    histogram: values(text(8)?)?,
                },
            ))
        })();
        if let Some((rows, cs)) = parsed {
            ts.rows = rows;
            ts.columns[c] = Some(cs);
            any = true;
        }
    }
    any.then_some(ts)
}

/// The key bytes of a value: how statistics compare values (spec 3.2).
pub fn order_key(v: &Value) -> Vec<u8> {
    key::encode(std::slice::from_ref(v))
}
