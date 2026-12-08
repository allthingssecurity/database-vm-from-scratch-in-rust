//! A column copy (spec 5.7, chapter 19): the rows of one keyspace,
//! kept a second time, column by column, in a keyspace of its own.
//!
//! The rows are cut, in key order, into **groups** of up to 1,024 rows
//! (a group that grows past 2,048 by inserts in its middle splits in
//! two). For each group the copy holds one **chunk** per column (spec
//! 3.4), and a header with the group's row count and, per column, its
//! NULL count and **zone map** (the smallest and largest value). The
//! columns are the key's parts, then the row's columns. The copy's key
//! is `(part, first)`: `first` is the key of the group's first row,
//! part 0 the header and part i the chunk of column i - 1. So one
//! column's chunks lie next to each other in key order, and a scan of
//! two columns of a wide table reads those two columns' pages only.
//!
//! ```text
//! (0, first) -> (rows, key parts, directions, columns,
//!                nulls, min, max, ...)     one triple per column
//! (i, first) -> chunk of column i - 1
//! ```
//!
//! Writing one row rewrites its group: every column's chunk is decoded,
//! changed and encoded again. That is the price of the copy, paid in the
//! transaction that writes the row, so the copy is never behind.

use crate::StoreError;
use crate::btree::BTree;
use crate::cursor::{Cursor, Seek};
use platodb_format::chunk;
use platodb_format::key::{self, Dir};
use platodb_format::{Value, row};

/// A key and its row, as the table's tree holds them.
pub type Pair = (Vec<u8>, Vec<u8>);

/// The catalog definition of a column copy starts with this, then the
/// name of its table: `COLUMNS OF posts`.
pub const MARK: &str = "COLUMNS OF ";

/// The table a catalog definition makes a copy of, if it is a copy's.
pub fn copy_of(definition: &str) -> Option<&str> {
    definition.strip_prefix(MARK)
}

/// The name of a table's column copy.
pub fn copy_name(table: &str) -> String {
    format!("{table}_columns")
}

/// A new group starts when the last one has this many rows.
pub const GROUP_ROWS: usize = 1024;
/// A group with more rows than this splits in two.
pub const MAX_GROUP_ROWS: usize = 2048;

/// A column's NULL count and zone map in one group.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub nulls: u64,
    /// None when the column has no value, or values of several types.
    pub range: Option<(Value, Value)>,
}

/// A group's header.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    /// The key of its first row.
    pub first: Vec<u8>,
    pub rows: usize,
    /// How many of the columns are the key's parts, and their
    /// directions (bit i set: part i descending).
    pub key_parts: usize,
    pub dirs: u64,
    pub zones: Vec<Zone>,
}

impl Header {
    pub fn columns(&self) -> usize {
        self.zones.len()
    }
}

/// The copy's key for part `part` of the group that starts at `first`.
pub fn part_key(part: usize, first: &[u8]) -> Vec<u8> {
    key::encode(&[Value::Int(part as i64), Value::Bytes(first.to_vec())])
}

fn damaged(t: &BTree, what: impl Into<String>) -> StoreError {
    StoreError::Corrupt {
        page: t.root(),
        what: format!("column copy: {}", what.into()),
    }
}

fn refused(msg: impl Into<String>) -> StoreError {
    StoreError::Catalog {
        code: "42809",
        msg: msg.into(),
    }
}

/// The part and first key of a copy's key.
pub fn split_key(t: &BTree, k: &[u8]) -> Result<(usize, Vec<u8>), StoreError> {
    match key::decode(k).map_err(StoreError::Format)?.as_slice() {
        [(Value::Int(p), Dir::Asc), (Value::Bytes(f), Dir::Asc)] if *p >= 0 => {
            Ok((*p as usize, f.clone()))
        }
        _ => Err(damaged(t, "a key that is not (part, first)")),
    }
}

/// A header back from its stored row.
pub fn read_header(
    t: &BTree,
    first: &[u8],
    v: &[u8],
) -> Result<Header, StoreError> {
    let vs = row::decode(v).map_err(StoreError::Format)?;
    let int = |i: usize| match vs.get(i) {
        Some(Value::Int(n)) if *n >= 0 => Ok(*n as u64),
        _ => Err(damaged(t, "a group header that is not a header")),
    };
    let (rows, parts, dirs, cols) = (int(0)?, int(1)?, int(2)?, int(3)?);
    if vs.len() as u64 != 4 + 3 * cols || parts > cols || rows == 0 {
        return Err(damaged(t, "a group header of the wrong size"));
    }
    let mut zones = Vec::new();
    for c in 0..cols as usize {
        let (lo, hi) = (&vs[5 + 3 * c], &vs[6 + 3 * c]);
        zones.push(Zone {
            nulls: int(4 + 3 * c)?,
            range: match lo {
                Value::Null => None,
                _ => Some((lo.clone(), hi.clone())),
            },
        });
    }
    Ok(Header {
        first: first.to_vec(),
        rows: rows as usize,
        key_parts: parts as usize,
        dirs,
        zones,
    })
}

/// One group, decoded: its header and every column's values.
struct Group {
    header: Header,
    cols: Vec<Vec<Value>>,
}

impl Group {
    fn rows(&self) -> usize {
        self.cols.first().map_or(0, Vec::len)
    }

    /// Row i's key, as the keyspace stores it.
    fn key(&self, i: usize) -> Vec<u8> {
        let parts: Vec<(Value, Dir)> = (0..self.header.key_parts)
            .map(|p| {
                let d = if self.header.dirs >> p & 1 == 1 {
                    Dir::Desc
                } else {
                    Dir::Asc
                };
                (self.cols[p][i].clone(), d)
            })
            .collect();
        key::encode_dir(&parts)
    }

    /// Where `k` is, or would go, among the group's keys.
    fn find(&self, k: &[u8]) -> Result<usize, usize> {
        let (mut lo, mut hi) = (0, self.rows());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.key(mid).as_slice().cmp(k) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Ok(mid),
            }
        }
        Err(lo)
    }
}

/// A keyspace's row as the copy's columns: the key's parts, then the
/// row's columns; and the key's directions.
fn columns_of(
    k: &[u8],
    v: &[u8],
) -> Result<(Vec<Value>, usize, u64), StoreError> {
    let parts = key::decode(k).map_err(StoreError::Format)?;
    let mut dirs = 0u64;
    let mut cols = Vec::new();
    for (i, (val, d)) in parts.into_iter().enumerate() {
        if d == Dir::Desc && i < 64 {
            dirs |= 1 << i;
        }
        cols.push(val);
    }
    let n = cols.len();
    cols.extend(row::decode(v).map_err(StoreError::Format)?);
    Ok((cols, n, dirs))
}

fn load(t: &BTree, header: Header) -> Result<Group, StoreError> {
    let mut cols = Vec::with_capacity(header.columns());
    for c in 0..header.columns() {
        let v = t
            .get(&part_key(c + 1, &header.first))?
            .ok_or_else(|| damaged(t, format!("a group without column {c}")))?;
        let ch = chunk::decode(&v).map_err(StoreError::Format)?;
        if ch.data.len() != header.rows {
            return Err(damaged(t, "a chunk with another row count"));
        }
        cols.push(ch.data.values());
    }
    Ok(Group { header, cols })
}

/// Writes a group under the key of its first row; the parts of `old`,
/// if its first row was another, are removed.
fn store(
    t: &BTree,
    g: &mut Group,
    old: Option<&[u8]>,
) -> Result<(), StoreError> {
    let first = g.key(0);
    if let Some(o) = old.filter(|o| *o != first.as_slice()) {
        for p in 0..=g.cols.len() {
            t.delete(&part_key(p, o))?;
        }
    }
    let mut h = vec![
        Value::Int(g.rows() as i64),
        Value::Int(g.header.key_parts as i64),
        Value::Int(g.header.dirs as i64),
        Value::Int(g.cols.len() as i64),
    ];
    for (c, vals) in g.cols.iter().enumerate() {
        let nulls = vals.iter().filter(|v| matches!(v, Value::Null)).count();
        let (lo, hi) = chunk::zone(vals).unwrap_or((Value::Null, Value::Null));
        h.extend([Value::Int(nulls as i64), lo, hi]);
        t.put(&part_key(c + 1, &first), &chunk::encode(vals))?;
    }
    t.put(&part_key(0, &first), &row::encode(&h))?;
    g.header.first = first;
    Ok(())
}

fn remove(t: &BTree, g: &Group) -> Result<(), StoreError> {
    for p in 0..=g.cols.len() {
        t.delete(&part_key(p, &g.header.first))?;
    }
    Ok(())
}

/// The header of the group a key belongs in: the last group whose
/// first key is not after it, or the first group; None for an empty
/// copy. Also whether it is the copy's last group.
fn group_for(
    t: &BTree,
    k: &[u8],
) -> Result<Option<(Header, bool)>, StoreError> {
    let mut c = Cursor::new(t);
    c.seek(&part_key(0, k), Seek::Le)?;
    let on_header = |c: &Cursor| -> Result<bool, StoreError> {
        Ok(c.valid() && split_key(t, c.key())?.0 == 0)
    };
    if !on_header(&c)? {
        c.seek(&part_key(0, &[]), Seek::Ge)?;
        if !on_header(&c)? {
            return Ok(None);
        }
    }
    let (_, first) = split_key(t, c.key())?;
    let h = read_header(t, &first, &c.value()?)?;
    c.next()?;
    let last = !on_header(&c)?;
    Ok(Some((h, last)))
}

/// Spec 5.7: keeps the keyspace's row under key `k` in the copy, a new
/// row or one that replaces the row with that key.
pub fn put_row(t: &BTree, k: &[u8], v: &[u8]) -> Result<(), StoreError> {
    let (cols, parts, dirs) = columns_of(k, v)?;
    let new = |first: &[u8]| Group {
        header: Header {
            first: first.to_vec(),
            rows: 1,
            key_parts: parts,
            dirs,
            zones: Vec::new(),
        },
        cols: cols.iter().map(|v| vec![v.clone()]).collect(),
    };
    let Some((h, last)) = group_for(t, k)? else {
        return store(t, &mut new(k), None);
    };
    if h.columns() != cols.len() || h.key_parts != parts || h.dirs != dirs {
        return Err(refused(format!(
            "the row has {} columns ({parts} in its key), the column copy \
             {} ({} in its key)",
            cols.len(),
            h.columns(),
            h.key_parts
        )));
    }
    // Appending past a full last group starts a new one: a load in key
    // order fills groups of GROUP_ROWS and rewrites nothing.
    if last && h.rows >= GROUP_ROWS && k > h.first.as_slice() {
        let g = load(t, h)?;
        if k > g.key(g.rows() - 1).as_slice() {
            return store(t, &mut new(k), None);
        }
        return insert_into(t, g, k, cols);
    }
    insert_into(t, load(t, h)?, k, cols)
}

fn insert_into(
    t: &BTree,
    mut g: Group,
    k: &[u8],
    cols: Vec<Value>,
) -> Result<(), StoreError> {
    let old = g.header.first.clone();
    match g.find(k) {
        Ok(i) => {
            for (c, v) in cols.into_iter().enumerate() {
                g.cols[c][i] = v;
            }
        }
        Err(i) => {
            for (c, v) in cols.into_iter().enumerate() {
                g.cols[c].insert(i, v);
            }
        }
    }
    if g.rows() <= MAX_GROUP_ROWS {
        return store(t, &mut g, Some(&old));
    }
    // Split in two halves: the first keeps the group's key.
    let half = g.rows() / 2;
    let mut second = Group {
        header: g.header.clone(),
        cols: g.cols.iter_mut().map(|c| c.split_off(half)).collect(),
    };
    store(t, &mut g, Some(&old))?;
    store(t, &mut second, None)
}

/// Spec 5.7: removes the row with key `k` from the copy. False if the
/// copy has no such row.
pub fn delete_row(t: &BTree, k: &[u8]) -> Result<bool, StoreError> {
    let Some((h, _)) = group_for(t, k)? else {
        return Ok(false);
    };
    let mut g = load(t, h)?;
    let Ok(i) = g.find(k) else {
        return Ok(false);
    };
    for c in &mut g.cols {
        c.remove(i);
    }
    if g.rows() == 0 {
        remove(t, &g)?;
        return Ok(true);
    }
    let old = g.header.first.clone();
    store(t, &mut g, Some(&old))?;
    Ok(true)
}

/// What building or reading a copy counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Built {
    pub rows: u64,
    pub groups: u64,
}

/// Fills an empty copy from the keyspace's tree, in key order: groups
/// of GROUP_ROWS rows, each written once.
pub fn build(rows: &BTree, copy: &BTree) -> Result<Built, StoreError> {
    let mut c = Cursor::scan(rows);
    c.first()?;
    let mut out = Built::default();
    let mut g: Option<Group> = None;
    while c.valid() {
        let v = c.value()?;
        let (cols, parts, dirs) = columns_of(c.key(), &v)?;
        let fresh = g.as_ref().is_none_or(|g| g.rows() >= GROUP_ROWS);
        if fresh {
            if let Some(mut done) = g.take() {
                store(copy, &mut done, None)?;
                out.groups += 1;
            }
            g = Some(Group {
                header: Header {
                    first: c.key().to_vec(),
                    rows: 0,
                    key_parts: parts,
                    dirs,
                    zones: Vec::new(),
                },
                cols: vec![Vec::new(); cols.len()],
            });
        }
        let cur = g.as_mut().expect("a group");
        if cur.cols.len() != cols.len() || cur.header.key_parts != parts {
            return Err(refused(
                "the keyspace's rows do not all have the same columns",
            ));
        }
        for (i, v) in cols.into_iter().enumerate() {
            cur.cols[i].push(v);
        }
        out.rows += 1;
        c.next()?;
    }
    if let Some(mut done) = g {
        store(copy, &mut done, None)?;
        out.groups += 1;
    }
    Ok(out)
}

/// Every group's header, in key order.
pub fn headers(t: &BTree) -> Result<Vec<Header>, StoreError> {
    let mut out = Vec::new();
    let mut c = Cursor::new(t);
    c.seek(&part_key(0, &[]), Seek::Ge)?;
    while c.valid() {
        let (part, first) = split_key(t, c.key())?;
        if part != 0 {
            break;
        }
        out.push(read_header(t, &first, &c.value()?)?);
        c.next()?;
    }
    Ok(out)
}

/// The copy's rows back as the keyspace's pairs, in key order, and
/// every rule of spec 5.7 checked on the way: each group's chunks
/// decode to its row count, its header's zones match its values, its
/// first key is its first row's, and keys rise across groups. What
/// `platodb check` compares with the keyspace.
pub fn rows(t: &BTree) -> Result<Vec<Pair>, StoreError> {
    let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut parts = 0;
    for h in headers(t)? {
        parts += 1 + h.columns();
        let zones = h.zones.clone();
        let g = load(t, h)?;
        if g.key(0) != g.header.first {
            return Err(damaged(t, "a group under another key"));
        }
        for (c, vals) in g.cols.iter().enumerate() {
            let nulls = vals.iter().filter(|v| matches!(v, Value::Null));
            let z = Zone {
                nulls: nulls.count() as u64,
                range: chunk::zone(vals),
            };
            if z != zones[c] {
                return Err(damaged(t, format!("a zone map of column {c}")));
            }
        }
        let kp = g.header.key_parts;
        for i in 0..g.rows() {
            let k = g.key(i);
            if out.last().is_some_and(|(p, _)| *p >= k) {
                return Err(damaged(t, "keys out of order"));
            }
            let vals: Vec<Value> =
                g.cols[kp..].iter().map(|c| c[i].clone()).collect();
            out.push((k, row::encode(&vals)));
        }
    }
    let mut keys = 0;
    let mut c = Cursor::new(t);
    c.first()?;
    while c.valid() {
        keys += 1;
        c.next()?;
    }
    if keys != parts {
        return Err(damaged(
            t,
            format!("{keys} keys where the groups need {parts}"),
        ));
    }
    Ok(out)
}

/// What `platodb columns` prints for one column: its chunks by encoding
/// and their bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnReport {
    pub chunks: [u64; 5],
    pub bytes: u64,
    pub values: u64,
    pub nulls: u64,
}

/// Per column, the encodings its chunks chose and their bytes; and the
/// groups and the headers' bytes.
pub fn report(t: &BTree) -> Result<(Vec<ColumnReport>, u64, u64), StoreError> {
    let mut cols: Vec<ColumnReport> = Vec::new();
    let mut c = Cursor::new(t);
    c.first()?;
    let (mut groups, mut header_bytes) = (0u64, 0u64);
    while c.valid() {
        let (part, _) = split_key(t, c.key())?;
        let v = c.value()?;
        if part == 0 {
            groups += 1;
            header_bytes += v.len() as u64;
        } else {
            let ch = chunk::decode(&v).map_err(StoreError::Format)?;
            if cols.len() < part {
                cols.resize(part, ColumnReport::default());
            }
            let r = &mut cols[part - 1];
            r.chunks[ch.encoding as usize] += 1;
            r.bytes += v.len() as u64;
            r.values += ch.data.len() as u64;
            r.nulls += (0..ch.data.len())
                .filter(|&i| matches!(ch.data.get(i), Value::Null))
                .count() as u64;
        }
        c.next()?;
    }
    Ok((cols, groups, header_bytes))
}

/// The header of the group after the one that starts at `after`, or of
/// the first group: how a scan moves (spec 5.7). None past the last.
pub fn next_group(
    t: &BTree,
    after: Option<&[u8]>,
) -> Result<Option<Header>, StoreError> {
    let mut c = Cursor::new(t);
    match after {
        None => c.seek(&part_key(0, &[]), Seek::Ge)?,
        Some(f) => {
            c.seek(&part_key(0, f), Seek::Ge)?;
            if c.valid() && split_key(t, c.key())?.1 == f {
                c.next()?;
            }
        }
    }
    if !c.valid() {
        return Ok(None);
    }
    let (part, first) = split_key(t, c.key())?;
    if part != 0 {
        return Ok(None);
    }
    read_header(t, &first, &c.value()?).map(Some)
}

/// Column `col` of a group, decoded, with the row count checked.
pub fn chunk(
    t: &BTree,
    h: &Header,
    col: usize,
) -> Result<chunk::Chunk, StoreError> {
    let v = t
        .get(&part_key(col + 1, &h.first))?
        .ok_or_else(|| damaged(t, format!("a group without column {col}")))?;
    let ch = chunk::decode(&v).map_err(StoreError::Format)?;
    if ch.data.len() != h.rows {
        return Err(damaged(t, "a chunk with another row count"));
    }
    Ok(ch)
}
