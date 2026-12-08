//! Chapter 19: `platodb columns FILE TABLE`, a table's column copy (spec
//! 5.7) column by column: which encodings its chunks chose (spec 3.4),
//! their bytes, and the pages of the copy beside the pages of the rows.

use crate::kv::count;
use platodb_sql::Table;
use platodb_store::check::check;
use platodb_store::{BTree, Cursor, catalog, columns};

fn pages(pager: &platodb_store::Pager, root: u32) -> u64 {
    let r = check(pager, &[root]);
    r.levels.iter().map(|l| l.pages).sum::<u64>() + r.overflow_pages
}

pub fn report(args: &[String]) -> Result<(), String> {
    let [path, table] = args else {
        return Err("usage: platodb columns FILE TABLE".into());
    };
    let mut pager = crate::inspect::open(path)?;
    let e = |e: platodb_store::StoreError| e.to_string();
    pager.begin().map_err(e)?;
    print(&pager, table)?;
    pager.rollback().map_err(e)?;
    pager.close().map_err(|e| e.to_string())
}

fn print(pager: &platodb_store::Pager, table: &str) -> Result<(), String> {
    let e = |e: platodb_store::StoreError| e.to_string();
    let ks = catalog::require(pager, table).map_err(e)?;
    let def = ks.table.clone().ok_or(format!("{table} is not a table"))?;
    let t = Table::parse(&def).map_err(|e| e.to_string())?;
    let copy = catalog::lookup(pager, &columns::copy_name(table))
        .map_err(e)?
        .ok_or(format!("table {table} has no column copy"))?;
    let rows = BTree::open(pager, ks.root);
    let (mut n, mut bytes) = (0u64, 0u64);
    let mut c = Cursor::new(&rows);
    c.first().map_err(e)?;
    while c.valid() {
        n += 1;
        bytes += (c.key().len() + c.value().map_err(e)?.len()) as u64;
        c.next().map_err(e)?;
    }
    println!(
        "{table}: {}, {bytes} bytes of keys and rows, {}",
        count(n, "row"),
        count(pages(pager, ks.root), "page")
    );
    let tree = BTree::open(pager, copy.root);
    let (cols, groups, header_bytes) = columns::report(&tree).map_err(e)?;
    let chunk_bytes: u64 = cols.iter().map(|c| c.bytes).sum();
    println!(
        "{}: {}, {header_bytes} bytes of headers, {chunk_bytes} bytes of \
         chunks, {}",
        copy.name,
        count(groups, "group"),
        count(pages(pager, copy.root), "page")
    );
    // The copy's columns: the key's parts, then the row's (spec 5.7).
    let order: Vec<usize> =
        t.key.iter().copied().chain(t.value_columns()).collect();
    let names: Vec<(String, &str)> = (0..cols.len())
        .map(|i| match order.get(i) {
            Some(&c) => (t.columns[c].name.clone(), t.columns[c].ty.name()),
            None => (format!("column {i}"), "?"),
        })
        .collect();
    let w = names.iter().map(|n| n.0.len()).max().unwrap_or(0);
    for (r, (name, ty)) in cols.iter().zip(&names) {
        let encs: Vec<String> = r
            .chunks
            .iter()
            .enumerate()
            .filter(|x| *x.1 > 0)
            .map(|(k, m)| format!("{} {m}", platodb_format::chunk::NAMES[k]))
            .collect();
        println!(
            "  {name:<w$} {ty:<9} {:>8} bytes for {} values ({} NULL): {}",
            r.bytes,
            r.values,
            r.nulls,
            encs.join(", ")
        );
    }
    Ok(())
}
