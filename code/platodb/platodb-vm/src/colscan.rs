//! Chapter 19: what a column cursor holds while it runs (spec 2.3.4).
//!
//! It stands on one group of rows of a column copy (spec 5.7): the
//! group's header, the chunks read so far (a column no instruction asks
//! for is never read), the rows its filters selected, and the selected
//! row it stands on. `sel_*` narrows the selection one column at a time
//! (**vectorized**: one dispatch for up to 2,048 rows), asking the zone
//! map first; `col_*` folds a column of the selected rows into a
//! register; `row_first`, `row_next` and `col` hand the selected rows
//! to ordinary instructions one at a time.

use crate::eval::{self, Fault, fault};
use crate::interp::Stats;
use crate::op::Op;
use crate::program::Type;
use platodb_format::Value;
use platodb_format::chunk::Data;
use platodb_store::BTree;
use platodb_store::columns::{self, Header, Zone};

#[derive(Default)]
pub(crate) struct ColScan {
    group: Option<Header>,
    chunks: Vec<Option<Data>>,
    sel: Vec<u32>,
    at: Option<usize>,
}

fn no_group(c: usize) -> Fault {
    fault("24000", format!("column cursor c{c} is not on a group"))
}

fn no_row(c: usize) -> Fault {
    fault("24000", format!("column cursor c{c} is not on a row"))
}

impl ColScan {
    fn enter(&mut self, h: Option<Header>, stats: &mut Stats) -> bool {
        self.chunks.clear();
        self.at = None;
        self.sel.clear();
        if let Some(h) = &h {
            stats.groups += 1;
            self.chunks.resize(h.columns(), None);
            self.sel.extend(0..h.rows as u32);
        }
        self.group = h;
        self.group.is_some()
    }

    /// `first`: the first group, every row selected.
    pub fn first(
        &mut self,
        t: &BTree,
        stats: &mut Stats,
    ) -> Result<bool, Fault> {
        let h = columns::next_group(t, None)?;
        Ok(self.enter(h, stats))
    }

    /// `next`: the group after this one.
    pub fn next(
        &mut self,
        t: &BTree,
        c: usize,
        stats: &mut Stats,
    ) -> Result<bool, Fault> {
        let first = self
            .group
            .as_ref()
            .ok_or_else(|| no_group(c))?
            .first
            .clone();
        let h = columns::next_group(t, Some(&first))?;
        Ok(self.enter(h, stats))
    }

    fn header(&self, c: usize) -> Result<&Header, Fault> {
        self.group.as_ref().ok_or_else(|| no_group(c))
    }

    /// Column `n` of the group, read on first use. None past the
    /// copy's columns: NULL in every row, as `column` gives for a row
    /// with fewer columns.
    fn chunk(
        &mut self,
        t: &BTree,
        c: usize,
        n: usize,
        stats: &mut Stats,
    ) -> Result<Option<&Data>, Fault> {
        let h = self.group.as_ref().ok_or_else(|| no_group(c))?;
        if n >= h.columns() {
            return Ok(None);
        }
        if self.chunks[n].is_none() {
            let ch = columns::chunk(t, h, n)?;
            stats.chunks += 1;
            self.chunks[n] = Some(ch.data);
        }
        Ok(self.chunks[n].as_ref())
    }

    /// `sel_*`: keeps the selected rows whose value in column `n`
    /// compares true with `v` (spec 11.3's order; NULL is never true).
    /// Returns the values it looked at, for the fuel.
    pub fn select(
        &mut self,
        t: &BTree,
        c: usize,
        op: Op,
        n: usize,
        v: &Value,
        stats: &mut Stats,
    ) -> Result<u64, Fault> {
        let cmp = op.sel_cmp().expect("a sel_ instruction");
        self.at = None;
        let h = self.header(c)?;
        match zone_says(cmp, h.zones.get(n), h.rows, v) {
            Some(all) => {
                stats.zone_skips += 1;
                if !all {
                    self.sel.clear();
                }
                return Ok(0);
            }
            None if self.sel.is_empty() => return Ok(0),
            None => {}
        }
        let looked = self.sel.len() as u64;
        stats.values += looked;
        let mut sel = std::mem::take(&mut self.sel);
        let pass = |x: &Value| eval::compare(cmp, x, v) == Value::Bool(true);
        match self.chunk(t, c, n, stats)? {
            None => sel.clear(),
            // A dictionary's entries are compared once each, not once
            // per row: the codes say which rows pass.
            Some(Data::Coded { dict, codes }) => {
                let ok: Vec<bool> = dict.iter().map(pass).collect();
                sel.retain(|&i| ok[codes[i as usize] as usize]);
            }
            Some(Data::Values(vs)) => sel.retain(|&i| pass(&vs[i as usize])),
        }
        self.sel = sel;
        Ok(looked)
    }

    /// `row_first`: on the first selected row; false if there is none.
    pub fn row_first(&mut self, c: usize) -> Result<bool, Fault> {
        self.header(c)?;
        self.at = (!self.sel.is_empty()).then_some(0);
        Ok(self.at.is_some())
    }

    /// `row_next`: on the next selected row; false after the last.
    pub fn row_next(&mut self, c: usize) -> Result<bool, Fault> {
        let i = self.at.ok_or_else(|| no_row(c))?;
        self.at = (i + 1 < self.sel.len()).then_some(i + 1);
        Ok(self.at.is_some())
    }

    /// `col`: column `n` of the row the cursor stands on.
    pub fn value(
        &mut self,
        t: &BTree,
        c: usize,
        n: usize,
        stats: &mut Stats,
    ) -> Result<Value, Fault> {
        let i = self.at.ok_or_else(|| no_row(c))?;
        let row = self.sel[i] as usize;
        stats.values += 1;
        Ok(match self.chunk(t, c, n, stats)? {
            None => Value::Null,
            Some(d) => d.get(row).clone(),
        })
    }

    /// `sel_count`, `col_count`, `col_sum`, `col_min`, `col_max`: the
    /// selected rows folded into `acc`, as the aggregate's code would
    /// fold them one row at a time (query.rs `Aggs::step`): NULLs
    /// skipped, the first value starts a sum, a minimum or a maximum,
    /// an int added to a float register is made a float first. Returns
    /// the new value and the values looked at.
    #[allow(clippy::too_many_arguments)]
    pub fn fold(
        &mut self,
        t: &BTree,
        c: usize,
        op: Op,
        n: usize,
        acc: &Value,
        acc_ty: Type,
        stats: &mut Stats,
    ) -> Result<(Value, u64), Fault> {
        self.header(c)?;
        let count = |k: usize| eval::arith(Op::Add, acc, &Value::Int(k as i64));
        if op == Op::SelCount {
            return Ok((count(self.sel.len())?, 0));
        }
        // No row selected: nothing to fold, and no chunk to read.
        if self.sel.is_empty() {
            return Ok((
                if op == Op::ColCount {
                    count(0)?
                } else {
                    acc.clone()
                },
                0,
            ));
        }
        let looked = self.sel.len() as u64;
        stats.values += looked;
        let sel = std::mem::take(&mut self.sel);
        let r = match self.chunk(t, c, n, stats)? {
            None if op == Op::ColCount => count(0),
            None => Ok(acc.clone()),
            Some(d) => {
                let vals = sel.iter().map(|&i| d.get(i as usize));
                fold_values(op, vals, acc, acc_ty)
            }
        };
        self.sel = sel;
        Ok((r?, looked))
    }
}

fn fold_values<'v>(
    op: Op,
    vals: impl Iterator<Item = &'v Value>,
    acc: &Value,
    acc_ty: Type,
) -> Result<Value, Fault> {
    let mut acc = acc.clone();
    let mut n = 0i64;
    for x in vals.filter(|x| !matches!(x, Value::Null)) {
        match op {
            Op::ColCount => n += 1,
            Op::ColSum => {
                let x = match x {
                    Value::Int(_) if acc_ty == Type::Float => {
                        eval::cast(x, Type::Float)?
                    }
                    x => x.clone(),
                };
                acc = match acc {
                    Value::Null => x,
                    a => eval::arith(Op::Add, &a, &x)?,
                };
            }
            _ => {
                let cmp = if op == Op::ColMin { Op::Lt } else { Op::Gt };
                let better = matches!(acc, Value::Null)
                    || eval::compare(cmp, x, &acc) == Value::Bool(true);
                if better {
                    acc = x.clone();
                }
            }
        }
    }
    if op == Op::ColCount {
        return eval::arith(Op::Add, &acc, &Value::Int(n));
    }
    Ok(acc)
}

/// What the zone map says about `column cmp v` for a group of `rows`
/// rows: Some(false) if no row can pass, Some(true) if every row does,
/// None if the chunk must be read. Values compare in key order (spec
/// 11.3), the order the zone map's minimum and maximum were taken in.
fn zone_says(
    cmp: Op,
    z: Option<&Zone>,
    rows: usize,
    v: &Value,
) -> Option<bool> {
    if matches!(v, Value::Null) {
        return Some(false);
    }
    let Some(z) = z else {
        return Some(false);
    };
    if z.nulls as usize == rows {
        return Some(false);
    }
    let (lo, hi) = z.range.as_ref()?;
    let lt = |a: &Value, b: &Value| a.key_cmp(b).is_lt();
    let full = z.nulls == 0;
    let (none, all) = match cmp {
        Op::Eq => (
            lt(v, lo) || lt(hi, v),
            !lt(lo, v) && !lt(v, hi) && !lt(hi, v),
        ),
        Op::Lt => (!lt(lo, v), lt(hi, v)),
        Op::Le => (lt(v, lo), !lt(v, hi)),
        Op::Gt => (!lt(v, hi), lt(v, lo)),
        _ => (lt(hi, v), !lt(lo, v)),
    };
    if none {
        Some(false)
    } else if all && full {
        Some(true)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_map_answers_only_when_it_knows() {
        let z = Zone {
            nulls: 0,
            range: Some((Value::Int(10), Value::Int(20))),
        };
        let says = |op, v: i64| zone_says(op, Some(&z), 5, &Value::Int(v));
        assert_eq!(says(Op::Eq, 9), Some(false));
        assert_eq!(says(Op::Eq, 15), None);
        assert_eq!(says(Op::Lt, 10), Some(false));
        assert_eq!(says(Op::Lt, 21), Some(true));
        assert_eq!(says(Op::Le, 20), Some(true));
        assert_eq!(says(Op::Gt, 20), Some(false));
        assert_eq!(says(Op::Gt, 9), Some(true));
        assert_eq!(says(Op::Ge, 10), Some(true));
        assert_eq!(says(Op::Ge, 21), Some(false));
        let one = Zone {
            nulls: 0,
            range: Some((Value::Int(7), Value::Int(7))),
        };
        assert_eq!(
            zone_says(Op::Eq, Some(&one), 3, &Value::Int(7)),
            Some(true)
        );
        // A NULL in the group: "every row passes" is never known.
        let some_null = Zone {
            nulls: 1,
            ..z.clone()
        };
        assert_eq!(
            zone_says(Op::Lt, Some(&some_null), 5, &Value::Int(99)),
            None
        );
        assert_eq!(zone_says(Op::Lt, Some(&z), 5, &Value::Null), Some(false));
    }
}
