//! The text form of the library's operations, one command a line: what
//! `platodb kv`, `platodb keyspace` and the conformance suite's `kv/`
//! cases type. Each command maps to one call of the API, so the text
//! and the Rust code run the same programs.
//!
//! ```text
//! create NAME key=TYPE,... [value=TYPE,...]   a keyspace with a schema
//! drop NAME                                    drop a keyspace
//! keyspaces                                    list them
//! get|put|del|scan|batch ...                   a KV request (kv::parse)
//! explain REQUEST...                           its program, as assembly
//! store NAME                                   keep a program in the file
//! run NAME [ARG...] | call NAME [ARG...]       run a program, by source
//!                                              or stored
//! ```
//!
//! Chapter 13 adds `sql`: one SQL statement, printed as the shell and the
//! conformance suite's `sql/` cases show it.
//!
//! Chapter 18 adds `sql` as a command of a script (`sql STATEMENT`) and
//! `txn REQUEST ; REQUEST ...`: requests of any front end, each `sql
//! STATEMENT` or a key-value request, linked into one program and run
//! as one transaction (`explain txn ...` prints that program).
//!
//! Chapter 19: `sql` prints what the layout policy did before a run
//! (`platodb: ... built its column copy ...`), above the run's output.
//!
//! Chapter 20: what `platodb sql FILE` prints for a text of statements
//! (`statements`) and what `platodb check FILE` prints (`check`) move
//! here from the command line, so that the browser build prints the
//! same lines for the same file.

use crate::{Database, Error, Result, Source, Stats, Type, Value, kv};
use platodb_format::literal::parse_value;
use platodb_store::check::check as check_pages;
use platodb_store::{Options, Pager, Vfs};
use std::fmt::Write;
use std::path::Path;

/// What a command printed: lines, and the counts of a run, if it ran a
/// program.
#[derive(Debug, Default)]
pub struct Out {
    pub lines: Vec<String>,
    pub stats: Option<Stats>,
}

/// One SQL statement: for a query, its result columns (`columns: name
/// text`) and its rows; for CREATE TABLE, the table made; for EXPLAIN,
/// the program's lines. Lines printed before an error stay in `out`.
pub fn sql(db: &Database, text: &str, out: &mut Out) -> Result<()> {
    let mut st = db.prepare(Source::sql(text))?;
    if st.is_host() {
        let r = st.step();
        // Chapter 22: BEGIN in a block, COMMIT outside one: a warning.
        out.lines.extend(db.take_notices());
        r?;
        out.lines.extend(st.message().map(str::to_string));
        return Ok(());
    }
    if st.is_explain() {
        while st.step()? {
            if let Value::Text(l) = st.column(0) {
                out.lines.push(l.clone());
            }
        }
        return Ok(());
    }
    // Chapter 19: what the layout policy did before the run started (in
    // its first step), printed first.
    let first = st.step();
    out.lines.extend(db.take_notices());
    if !st.columns().is_empty() {
        let mut l = String::from("columns:");
        for (i, c) in st.columns().iter().enumerate() {
            let sep = if i == 0 { " " } else { ", " };
            let _ = write!(l, "{sep}{} {}", c.name, c.ty.name());
        }
        out.lines.push(l);
    }
    let mut more = first?;
    while more {
        out.lines.push(row_text(st.row()));
        more = st.step()?;
    }
    out.stats = st.stats();
    Ok(())
}

/// Chapter 18: one request of a transaction, from its words: `sql` and
/// a SQL statement, or a key-value request (`put sessions 'Qa' 7 ...`),
/// with the request's arguments.
pub fn request(ws: &[String]) -> Result<(Source, Vec<Value>)> {
    match ws {
        [c, rest @ ..] if c == "sql" => {
            Ok((Source::sql(&rest.join(" ")), Vec::new()))
        }
        req => {
            let (op, a) = kv::parse(req)?;
            Ok((op.into(), a))
        }
    }
}

/// The requests of `txn`, split at the words `;`.
pub fn requests(ws: &[String]) -> Vec<Vec<String>> {
    ws.split(|w| w == ";").map(<[String]>::to_vec).collect()
}

/// Chapter 18: the requests linked into one program, which runs them in
/// one transaction: all of their writes, or (if any fails) none.
pub fn txn(db: &Database, reqs: &[Vec<String>], out: &mut Out) -> Result<()> {
    let (mut srcs, mut args) = (Vec::new(), Vec::new());
    for r in reqs {
        let (src, a) = request(r)?;
        srcs.push(src);
        args.extend(a);
    }
    let mut st = db.prepare_transaction(srcs)?;
    st.bind_all(&args)?;
    while st.step()? {
        out.lines.push(row_text(st.row()));
    }
    out.stats = st.stats();
    Ok(())
}

/// The program `txn` would run, as assembly.
pub fn explain_txn(db: &Database, reqs: &[Vec<String>]) -> Result<String> {
    let mut srcs = Vec::new();
    for r in reqs {
        srcs.push(request(r)?.0);
    }
    let st = db.prepare_transaction(srcs)?;
    Ok(platodb_vm::disassemble(st.program()))
}

fn row_text(row: &[Value]) -> String {
    let s: Vec<String> = row.iter().map(Value::to_string).collect();
    format!("({})", s.join(", "))
}

fn type_list(s: &str) -> Result<Vec<Type>> {
    s.split(',')
        .filter(|t| !t.is_empty())
        .map(|t| {
            Type::from_name(t)
                .ok_or_else(|| Error::Usage(format!("no type {t}")))
        })
        .collect()
}

/// A keyspace's line in a listing: its name and schema.
pub fn keyspace_line(ks: &crate::Keyspace) -> String {
    match &ks.schema {
        Some((k, v)) => format!(
            "{} ({}) -> ({})",
            ks.name,
            k.replace(' ', ", "),
            v.replace(' ', ", ")
        ),
        None => format!("{} (any) -> (any)", ks.name),
    }
}

/// Runs one command. `source` gives the assembly of a program named in
/// `run` and `store` (a file beside the script, for the suite).
pub fn command(
    db: &Database,
    ws: &[String],
    source: &dyn Fn(&str) -> Option<String>,
) -> Result<Out> {
    let usage = |m: &str| Error::Usage(m.to_string());
    let mut out = Out::default();
    let rows = |src: Source, args: &[Value], out: &mut Out| {
        let mut lines = Vec::new();
        let r = db.exec(src, args, |row| lines.push(row_text(row)));
        out.lines.append(&mut lines);
        out.stats = Some(r?);
        Ok::<(), Error>(())
    };
    let program = |name: &str| {
        source(name).ok_or_else(|| Error::Usage(format!("no program {name}")))
    };
    let args = |ws: &[String]| -> Result<Vec<Value>> {
        ws.iter()
            .map(|w| parse_value(w).map_err(Error::Usage))
            .collect()
    };
    match ws {
        [c, name, opts @ ..] if c == "create" => {
            let (mut key, mut value) = (None, Vec::new());
            for o in opts {
                match o.split_once('=') {
                    Some(("key", t)) => key = Some(type_list(t)?),
                    Some(("value", t)) => value = type_list(t)?,
                    _ => return Err(usage("create NAME key=T,.. value=T,..")),
                }
            }
            let key = key.ok_or_else(|| usage("create NAME key=T,.."))?;
            let ks = db.create_keyspace(name, &key, &value)?;
            out.lines.push(format!("created {}", keyspace_line(&ks)));
        }
        [c, name] if c == "drop" => {
            db.drop_keyspace(name)?;
            out.lines.push(format!("dropped {name}"));
        }
        [c] if c == "keyspaces" => {
            for ks in db.keyspaces()? {
                out.lines.push(keyspace_line(&ks));
            }
        }
        [c, t, reqs @ ..] if c == "explain" && t == "txn" => {
            let text = explain_txn(db, &requests(reqs))?;
            out.lines.extend(text.lines().map(str::to_string));
        }
        [c, rest @ ..] if c == "sql" => {
            sql(db, &rest.join(" "), &mut out)?;
        }
        [c, reqs @ ..] if c == "txn" => {
            txn(db, &requests(reqs), &mut out)?;
        }
        [c, req @ ..] if c == "explain" => {
            let (op, _) = kv::parse(req)?;
            let text = db.explain(op)?;
            out.lines.extend(text.lines().map(str::to_string));
        }
        [c, name] if c == "store" => {
            db.store_program(Source::Asm(program(name)?))?;
            out.lines.push(format!("stored {name}"));
        }
        [c, name, rest @ ..] if c == "run" => {
            rows(Source::Asm(program(name)?), &args(rest)?, &mut out)?;
        }
        [c, name, rest @ ..] if c == "call" => {
            rows(Source::stored(name), &args(rest)?, &mut out)?;
        }
        req => {
            let (op, a) = kv::parse(req)?;
            rows(op.into(), &a, &mut out)?;
        }
    }
    Ok(out)
}

/// `n` and the word, plural unless `n` is 1: `1 row`, `2 rows`.
pub fn count(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// The line of counts under a run: rows, changes, instructions, then
/// (chapter 14) the page fetches if `pages` gives them, and whatever
/// else the run did: items from paths, pairs sorted and their runs,
/// edges expanded, groups of column copies, pairs hashed.
pub fn counts_line(s: &Stats, pages: Option<u64>) -> String {
    let mut line = format!(
        "{}, {}, {}",
        count(s.rows, "row"),
        count(s.changes, "change"),
        count(s.steps, "instruction")
    );
    if let Some(n) = pages {
        let w = if n == 1 { "fetch" } else { "fetches" };
        let _ = write!(line, ", {n} page {w}");
    }
    if s.json_items > 0 {
        let _ = write!(line, ", {} from paths", count(s.json_items, "item"));
    }
    if s.sorted > 0 {
        let _ = write!(line, ", {} sorted", count(s.sorted, "pair"));
    }
    if s.sort_runs > 0 {
        let _ = write!(
            line,
            " in {} ({} written, {} read)",
            count(s.sort_runs, "run"),
            count(s.sort_pages_written, "page"),
            count(s.sort_pages_read, "page")
        );
    }
    if s.edges > 0 {
        let _ = write!(line, ", {} expanded", count(s.edges, "edge"));
    }
    if s.groups > 0 {
        let _ = write!(
            line,
            ", {} ({} read, {} skipped by zone maps, {})",
            count(s.groups, "group"),
            count(s.chunks, "chunk"),
            count(s.zone_skips, "filter"),
            count(s.values, "value")
        );
    }
    // Chapter 23: a group table's rows and groups, and the hash table
    // lookups (a row of the group before it needs none); the pairs a
    // top-N sorter dropped; and the instructions compiled code ran.
    if s.grouped > 0 {
        let _ = write!(
            line,
            ", {} into {} ({})",
            count(s.grouped, "row"),
            count(s.groups_made, "group"),
            count(s.group_probes, "lookup")
        );
    }
    if s.sort_dropped > 0 {
        let _ = write!(
            line,
            ", {} dropped by a top-N sorter",
            count(s.sort_dropped, "pair")
        );
    }
    if s.compiled > 0 {
        let _ = write!(
            line,
            ", {} of them compiled (entered {})",
            s.compiled,
            count(s.entries, "time")
        );
    }
    if s.hashed > 0 {
        let _ = write!(line, ", {} hashed", count(s.hashed, "pair"));
    }
    if s.hash_batches > 1 {
        let _ = write!(
            line,
            " in {} batches ({} written, {} read)",
            s.hash_batches,
            count(s.hash_pages_written, "page"),
            count(s.hash_pages_read, "page")
        );
    }
    line
}

/// Chapter 20: the statements of `text`, run one after the other as
/// `platodb sql FILE` runs them, each line of output handed to `emit`
/// (with `true` for an error and its caret, which the command line
/// prints on standard error). Statements end at a `;` outside quotes;
/// if the lexer cannot read the text, it goes in whole, so the error is
/// reported in place. With `pages`, the counts add the page fetches.
/// Returns how many statements failed.
pub fn statements(
    db: &Database,
    text: &str,
    pages: bool,
    emit: &mut dyn FnMut(&str, bool),
) -> usize {
    let stmts: Vec<String> = match platodb_sql::split(text) {
        Ok(s) => s.into_iter().map(|(_, t)| t.to_string()).collect(),
        Err(_) => vec![text.trim().to_string()],
    };
    let mut failed = 0;
    for st in &stmts {
        // Chapter 19: the pages a policy build or drop took are not the
        // statement's.
        let before = db.page_fetches() - db.policy_page_fetches();
        let mut out = Out::default();
        let r = sql(db, st, &mut out);
        for l in &out.lines {
            emit(l, false);
        }
        match r {
            Ok(()) => {
                if let Some(s) = out.stats {
                    let n = db.page_fetches() - db.policy_page_fetches();
                    let p = pages.then_some(n - before);
                    emit(&counts_line(&s, p), false);
                }
            }
            Err(e) => {
                failed += 1;
                emit(&e.to_string(), true);
                if let Some(c) = e.caret(st) {
                    emit(&c, true);
                }
            }
        }
    }
    failed
}

/// What recovery found in a pager's WAL, as `platodb check` and
/// `platodb inspect` print it.
pub fn wal_line(pager: &Pager) -> String {
    let (h, frames, _) = pager.wal_state();
    let r = pager.recovery();
    if frames == 0 {
        return format!("empty (seq {}, scan stopped: {})", h.seq, r.stop);
    }
    format!(
        "{} committed by {}, seq {} (scan stopped: {})",
        count(frames as u64, "frame"),
        count(r.commits as u64, "commit"),
        h.seq,
        r.stop
    )
}

/// Chapter 20: `platodb check FILE` on any Vfs. Recovery, then spec 4.4
/// to 4.6 on every page, read through the WAL; then (chapter 14) every
/// index against its table, through a `Database` opened with `host`.
/// Each line is handed to `emit` behind `name: `; the error says what
/// was wrong. The file must not be open in this process.
pub fn check(
    vfs: &dyn Vfs,
    path: &Path,
    name: &str,
    opts: Options,
    host: Box<dyn crate::Host>,
    emit: &mut dyn FnMut(&str),
) -> std::result::Result<(), String> {
    let pager =
        Pager::open(vfs, path, opts).map_err(|e| format!("{name}: {e}"))?;
    emit(&format!("{name}: wal {}", wal_line(&pager)));
    // The catalog (stored programs, chapter 11), the key-value tree, and
    // every keyspace the catalog names (chapter 12).
    let roots =
        platodb_store::catalog::roots(&pager).map_err(|e| e.to_string())?;
    let r = check_pages(&pager, &roots);
    if !r.problems.is_empty() {
        for p in r.problems.iter().take(20) {
            emit(&format!("{name}: {p}"));
        }
        return Err(format!("{name}: {} problems", r.problems.len()));
    }
    pager.close().map_err(|e| e.to_string())?;
    let db = Database::open_with(vfs, path, opts, host)
        .map_err(|e| format!("{name}: {e}"))?;
    let lines = db.check_indexes().map_err(|e| e.to_string());
    db.close().map_err(|e| e.to_string())?;
    let lines = lines?;
    let bad = lines.iter().filter(|l| !l.1).count();
    for (l, _) in &lines {
        emit(&format!("{name}: {l}"));
    }
    if bad > 0 {
        let what = if bad == 1 { "index" } else { "indexes" };
        return Err(format!("{name}: {bad} {what} wrong"));
    }
    let tree: u64 = r.levels.iter().map(|l| l.pages).sum();
    emit(&format!(
        "{name}: ok, {}, height {}; pages: {tree} tree, {} overflow, {} free",
        count(r.keys(), "key"),
        r.levels.len(),
        r.overflow_pages,
        r.free_pages
    ));
    Ok(())
}

/// Chapter 21: a timestamp as people write one, `YYYY-MM-DD HH:MM:SS`,
/// with `.ffffff` when it has microseconds: the text that spec 11.6's
/// input rules read back as the same timestamp. Years outside 0 to 9999
/// have no such text and keep their literal (`ts:N`).
pub fn timestamp_text(t: i64) -> String {
    const DAY: i64 = 86_400_000_000;
    let (days, micros) = (t.div_euclid(DAY), t.rem_euclid(DAY));
    // Days since 1970-01-01 to a civil date, after Howard Hinnant's
    // `civil_from_days` (proleptic Gregorian calendar, 400-year eras).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    if !(0..=9999).contains(&y) {
        return format!("ts:{t}");
    }
    let s = micros / 1_000_000;
    let mut out = format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        s / 3600,
        s / 60 % 60,
        s % 60
    );
    if micros % 1_000_000 != 0 {
        let _ = write!(out, ".{:06}", micros % 1_000_000);
    }
    out
}

/// Chapter 21: a value as plain text, for the shell's `list`, `csv`,
/// `table` and `line` modes and the C ABI's `pdb_column_text`: text as
/// it is, without quotes; a document as its JSON text; a timestamp as
/// `timestamp_text`; bytes as `\x` and hex (PostgreSQL's output); a
/// number or a boolean as its literal. NULL has none.
pub fn plain(v: &Value) -> Option<String> {
    Some(match v {
        Value::Null => return None,
        Value::Text(s) => s.clone(),
        Value::Json(b) => {
            platodb_format::json::to_text(b).unwrap_or_else(|_| v.to_string())
        }
        Value::Timestamp(t) => timestamp_text(*t),
        Value::Bytes(b) => {
            let mut s = String::from("\\x");
            for byte in b {
                let _ = write!(s, "{byte:02x}");
            }
            s
        }
        Value::Bool(_) | Value::Int(_) | Value::Float(_) => v.to_string(),
    })
}

/// Chapter 21: a value as a SQL literal that an INSERT reads back as the
/// same value, for `.dump`. Text, documents, timestamps, bytes and the
/// floats `nan`, `inf`, `-inf` are text literals, which the SQL front
/// end reads as the column's type when it compiles (spec 11.6).
pub fn sql_literal(v: &Value) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    match v {
        Value::Null => "NULL".to_string(),
        Value::Float(x) if !x.is_finite() => quote(&v.to_string()),
        Value::Bool(_) | Value::Int(_) | Value::Float(_) => v.to_string(),
        Value::Timestamp(t) => match timestamp_text(*t) {
            s if s.starts_with("ts:") => format!("CAST({t} AS timestamp)"),
            s => quote(&s),
        },
        _ => quote(&plain(v).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platodb_vm::input::timestamp;

    #[test]
    fn timestamp_text_reads_back() {
        for s in [
            "1970-01-01 00:00:00",
            "2026-12-07 10:00:00",
            "2000-02-29 23:59:59.000001",
            "1969-12-31 23:59:59.5",
            "0000-01-01 00:00:00",
            "9999-12-31 23:59:59.999999",
            "1600-03-01 12:30:00",
        ] {
            let t = timestamp(s).unwrap();
            let back = timestamp_text(t);
            assert_eq!(timestamp(&back), Ok(t), "{s} -> {back}");
        }
        assert_eq!(
            timestamp_text(1_797_120_000_000_000),
            "2026-12-13 00:00:00"
        );
        assert_eq!(timestamp_text(-1), "1969-12-31 23:59:59.999999");
        assert_eq!(timestamp_text(i64::MAX), format!("ts:{}", i64::MAX));
    }

    #[test]
    fn plain_and_sql_text() {
        let v = Value::Text("it's".into());
        assert_eq!(plain(&v).as_deref(), Some("it's"));
        assert_eq!(sql_literal(&v), "'it''s'");
        assert_eq!(plain(&Value::Null), None);
        assert_eq!(sql_literal(&Value::Bytes(vec![1, 0xab])), "'\\x01ab'");
        assert_eq!(sql_literal(&Value::Float(f64::NAN)), "'nan'");
        assert_eq!(sql_literal(&Value::Float(0.1)), "0.1");
        assert_eq!(
            sql_literal(&Value::Timestamp(i64::MIN)),
            format!("CAST({} AS timestamp)", i64::MIN)
        );
    }
}
