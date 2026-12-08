//! The shell's `.tables`, `.schema`, `.dump` and `.import` (chapter 21).
//!
//! A dump is a script the shell reads back: SQL statements, plus `.kv`
//! lines for key-value keyspaces, which SQL has no statement for. The
//! catalog keeps every table's and index's definition as a canonical
//! statement (spec 5.2, 5.3) and every graph's in `platodb_graph` (5.6),
//! so the schema part is those statements, in an order that works:
//! keyspaces and tables with their rows, then indexes, then graphs (which
//! find their indexes already made), then ANALYZE if the file had
//! statistics. platodb has no BEGIN and COMMIT across statements yet
//! (chapter 22), so where sqlite3's dump wraps one INSERT per row in a
//! transaction, ours writes 500 rows per INSERT: one commit each.

use platodb::{Database, Kv, Result, Source, Value, script};
use std::io::Write;
use std::path::Path;

const ROWS_PER_INSERT: usize = 500;
const PUTS_PER_BATCH: usize = 200;

fn internal(name: &str) -> bool {
    name.starts_with("platodb_")
}

/// The user's tables, by name, with their definitions.
pub fn tables(db: &Database) -> Result<Vec<(String, String)>> {
    Ok(db
        .keyspaces()?
        .into_iter()
        .filter_map(|k| Some((k.name, k.table?)))
        .filter(|(n, d)| d.starts_with("CREATE TABLE") && !internal(n))
        .collect())
}

/// The table an index definition (`CREATE INDEX i ON t (...)`) names.
fn index_table(def: &str) -> Option<&str> {
    let rest = def.split_once(" ON ")?.1;
    rest.split([' ', '(']).next()
}

/// Indexes, by name, with their definitions and their tables.
fn indexes(db: &Database) -> Result<Vec<(String, String, String)>> {
    let mut out = Vec::new();
    for k in db.keyspaces()? {
        let Some(def) = k.table else { continue };
        if def.starts_with("CREATE INDEX") || def.starts_with("CREATE UNIQUE") {
            let t = index_table(&def).unwrap_or_default().to_string();
            out.push((k.name, def, t));
        }
    }
    Ok(out)
}

/// Key-value keyspaces (no table behind them): `.kv create` lines.
fn keyspaces(db: &Database) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for k in db.keyspaces()? {
        if let (Some((key, value)), None) = (&k.schema, &k.table) {
            let mut l =
                format!(".kv create {} key={}", k.name, key.replace(' ', ","));
            if !value.is_empty() {
                l.push_str(&format!(" value={}", value.replace(' ', ",")));
            }
            out.push((k.name.clone(), l));
        }
    }
    Ok(out)
}

/// Every row of a query, as values.
fn rows(db: &Database, src: Source) -> Result<Vec<Vec<Value>>> {
    let mut rows = Vec::new();
    db.exec(src, &[], |r| rows.push(r.to_vec()))?;
    Ok(rows)
}

/// Property graphs' definitions, from `platodb_graph` (spec 5.6).
fn graphs(db: &Database) -> Result<Vec<String>> {
    let has = db.keyspaces()?.iter().any(|k| k.name == "platodb_graph");
    if !has {
        return Ok(Vec::new());
    }
    let q = Source::sql("SELECT definition FROM platodb_graph");
    Ok(rows(db, q)?
        .into_iter()
        .filter_map(|r| match r.into_iter().next() {
            Some(Value::Text(d)) => Some(d),
            _ => None,
        })
        .collect())
}

/// `.schema [NAME]`: the statements that make the file's keyspaces,
/// tables, indexes and graphs (or NAME's), each ending with `;`.
pub fn schema(db: &Database, name: Option<&str>) -> Result<Vec<String>> {
    let want = |n: &str| name.is_none_or(|w| w == n);
    let mut out = Vec::new();
    for (n, l) in keyspaces(db)? {
        if want(&n) {
            out.push(l);
        }
    }
    let idx = indexes(db)?;
    for (t, def) in tables(db)? {
        if want(&t) {
            out.push(format!("{def};"));
            for (_, d, of) in &idx {
                if *of == t {
                    out.push(format!("{d};"));
                }
            }
        }
    }
    for g in graphs(db)? {
        let gname = g.split_whitespace().nth(3).unwrap_or_default();
        if want(gname) {
            out.push(format!("{g};"));
        }
    }
    Ok(out)
}

/// `.dump [NAME]`: a script that makes the same database (or NAME).
pub fn dump(
    db: &Database,
    name: Option<&str>,
    out: &mut dyn Write,
) -> Result<()> {
    let want = |n: &str| name.is_none_or(|w| w == n);
    let mut w = |l: &str| {
        let _ = writeln!(out, "{l}");
    };
    w(&format!("-- platodb {} dump", env!("CARGO_PKG_VERSION")));
    for (n, create) in keyspaces(db)? {
        if !want(&n) {
            continue;
        }
        w(&create);
        let all = rows(db, Kv::scan(&n).into())?;
        for chunk in all.chunks(PUTS_PER_BATCH) {
            let puts: Vec<String> = chunk
                .iter()
                .map(|r| {
                    let v: Vec<String> =
                        r.iter().map(Value::to_string).collect();
                    format!("put {n} {}", v.join(" "))
                })
                .collect();
            w(&format!(".kv batch {}", puts.join(" ; ")));
        }
    }
    for (t, def) in tables(db)? {
        if !want(&t) {
            continue;
        }
        w(&format!("{def};"));
        let all = rows(db, Source::sql(&format!("SELECT * FROM {t}")))?;
        for chunk in all.chunks(ROWS_PER_INSERT) {
            let vals: Vec<String> = chunk
                .iter()
                .map(|r| {
                    let v: Vec<String> =
                        r.iter().map(script::sql_literal).collect();
                    format!("({})", v.join(", "))
                })
                .collect();
            w(&format!("INSERT INTO {t} VALUES {};", vals.join(", ")));
        }
    }
    for (i, def, t) in indexes(db)? {
        if want(&i) || want(&t) {
            w(&format!("{def};"));
        }
    }
    if name.is_none() {
        for g in graphs(db)? {
            w(&format!("{g};"));
        }
        if db.keyspaces()?.iter().any(|k| k.name == "platodb_stat") {
            w("ANALYZE;");
        }
    }
    Ok(())
}

/// The fields of a CSV text (RFC 4180): commas between fields, double
/// quotes around fields that hold commas, quotes or line breaks, `""` for
/// a quote. Each field says whether it was quoted, because an empty
/// field without quotes is NULL and `""` is the empty text.
fn csv_records(
    text: &str,
) -> std::result::Result<Vec<Vec<(String, bool)>>, String> {
    let (mut records, mut rec, mut field) =
        (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut inside, mut line) = (false, false, 1);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (inside, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => inside = false,
            (true, c) => {
                line += usize::from(c == '\n');
                field.push(c);
            }
            (false, '"') if field.is_empty() && !quoted => {
                inside = true;
                quoted = true;
            }
            (false, ',') => rec.push((
                std::mem::take(&mut field),
                std::mem::take(&mut quoted),
            )),
            (false, '\r') if chars.peek() == Some(&'\n') => {}
            (false, '\n') => {
                rec.push((
                    std::mem::take(&mut field),
                    std::mem::take(&mut quoted),
                ));
                records.push(std::mem::take(&mut rec));
                line += 1;
            }
            (false, c) => field.push(c),
        }
    }
    if inside {
        return Err(format!("line {line}: a quoted field does not end"));
    }
    if !field.is_empty() || quoted || !rec.is_empty() {
        rec.push((field, quoted));
        records.push(rec);
    }
    Ok(records)
}

/// `.import FILE TABLE`: the CSV file's first line names columns of the
/// table; each further line is a row. Fields go in as text literals,
/// which the SQL front end reads as each column's type (spec 11.6).
pub fn import_csv(
    db: &Database,
    file: &Path,
    table: &str,
) -> std::result::Result<u64, String> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let mut recs =
        csv_records(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if recs.is_empty() {
        return Err(format!("{}: no header line", file.display()));
    }
    let head: Vec<String> = recs.remove(0).into_iter().map(|f| f.0).collect();
    let mut done = 0u64;
    for (k, chunk) in recs.chunks(ROWS_PER_INSERT).enumerate() {
        let mut vals = Vec::new();
        for (i, r) in chunk.iter().enumerate() {
            if r.len() != head.len() {
                let line = k * ROWS_PER_INSERT + i + 2;
                return Err(format!(
                    "{}: line {line}: {} fields, the header has {}",
                    file.display(),
                    r.len(),
                    head.len()
                ));
            }
            let v: Vec<String> = r
                .iter()
                .map(|(f, q)| match (f.is_empty(), q) {
                    (true, false) => "NULL".to_string(),
                    _ => format!("'{}'", f.replace('\'', "''")),
                })
                .collect();
            vals.push(format!("({})", v.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES {}",
            head.join(", "),
            vals.join(", ")
        );
        let first = k * ROWS_PER_INSERT + 2;
        db.exec(Source::sql(&sql), &[], |_| {}).map_err(|e| {
            format!(
                "{}: lines {first} to {}: {e}",
                file.display(),
                first + chunk.len() - 1
            )
        })?;
        done += chunk.len() as u64;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_fields() {
        let r =
            csv_records("id,name\n1,\"Ada, \"\"the\"\" first\"\n2,\n3,\"\"\n")
                .unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(r[1][1], ("Ada, \"the\" first".to_string(), true));
        assert_eq!(r[2][1], (String::new(), false));
        assert_eq!(r[3][1], (String::new(), true));
        assert!(csv_records("1,\"open\n").is_err());
    }

    #[test]
    fn index_names_its_table() {
        assert_eq!(
            index_table("CREATE INDEX users_city ON users (city)"),
            Some("users")
        );
    }
}
