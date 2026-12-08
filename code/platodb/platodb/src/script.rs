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

use crate::{Database, Error, Result, Source, Stats, Type, Value, kv};
use platodb_format::literal::parse_value;
use std::fmt::Write;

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
        st.step()?;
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
