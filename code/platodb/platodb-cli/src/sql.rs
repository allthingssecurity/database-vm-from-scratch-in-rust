//! `platodb sql FILE [STATEMENTS]` (chapter 13): SQL statements on a
//! database file, from the argument or, without one, from standard
//! input. Each statement prints what the conformance suite's `sql/`
//! cases print: the result columns, the rows, and the counts, here with
//! the instructions the run took. An error is printed with psql's caret
//! under the place it is about, and the next statement runs anyway.
//!
//! Chapter 14: a run that sorted adds the pairs it sorted, and, if they
//! did not fit in sort memory, the runs it spilled beside the file and
//! their pages. `PLATODB_SORT_MEM=BYTES` sets that memory (4 MiB if
//! unset); `PLATODB_PAGES=1` adds the page fetches each statement made
//! from the buffer pool (a page fetched three times counts three);
//! `PLATODB_REFERENCE=1` runs every intrinsic as its reference program
//! in core instructions (spec 9.1).
//!
//! Chapter 15: a run that hashed adds the pairs it put in hash tables,
//! and, if they spilled, the batches and their pages.
//!
//! Chapter 17: a run that walked a graph adds the edges `expand` copied
//! (each went through a sorter, so it is a pair sorted too).
//! `PLATODB_DISABLE=hash,nested,index` keeps the planner from choosing
//! those join methods (hash joins, nested loops that scan, nested loops
//! that seek), unless nothing else can do the join: to compare plans.
//!
//! Chapter 16: a run that read documents adds the items its SQL/JSON
//! paths selected.

use crate::inspect::options;
use crate::kv;
use crate::vm::System;
use platodb::{Database, script};
use std::io::Read;
use std::path::Path;

pub fn run(args: &[String]) -> Result<(), String> {
    let (path, text) = match args {
        [path] => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("standard input: {e}"))?;
            (path, s)
        }
        [path, rest @ ..] => (path, rest.join(" ")),
        [] => return Err("usage: platodb sql FILE [STATEMENTS]".into()),
    };
    let host = System::from_env()?;
    let db = Database::open_os(Path::new(path), options(), Box::new(host))
        .map_err(|e| format!("{path}: {e}"))?;
    if let Ok(v) = std::env::var("PLATODB_SORT_MEM") {
        let n = v
            .parse::<u64>()
            .map_err(|_| format!("PLATODB_SORT_MEM: not a number: {v}"))?;
        db.set_sort_memory(Some(n));
    }
    db.set_reference_intrinsics(
        std::env::var("PLATODB_REFERENCE").is_ok_and(|v| v == "1"),
    );
    let pages = std::env::var("PLATODB_PAGES").is_ok_and(|v| v == "1");
    // Chapter 19: PLATODB_COLUMNS=off reads rows only: no column copy
    // is read, and the layout policy builds and drops none.
    if std::env::var("PLATODB_COLUMNS").is_ok_and(|v| v == "off") {
        db.set_column_scans(false);
        db.set_layout_policy(false);
    }
    if let Ok(v) = std::env::var("PLATODB_DISABLE") {
        let mut on = (true, true, true);
        // Chapter 23: hashagg (group tables) and topn (top-N sorters).
        let mut sort = (true, true);
        for m in v.split(',').map(str::trim).filter(|m| !m.is_empty()) {
            match m {
                "hash" => on.0 = false,
                "nested" => on.1 = false,
                "index" => on.2 = false,
                "hashagg" => sort.0 = false,
                "topn" => sort.1 = false,
                _ => {
                    return Err(format!(
                        "PLATODB_DISABLE: {m}: not hash, nested, index, \
                         hashagg or topn"
                    ));
                }
            }
        }
        db.set_join_methods(on.0, on.1, on.2);
        db.set_sort_methods(sort.0, sort.1);
    }
    // Chapter 20: the loop over the statements, and the counts they
    // print, live in the library, so the browser prints the same.
    let failed = script::statements(&db, &text, pages, &mut |l, err| {
        if err {
            eprintln!("{l}");
        } else {
            println!("{l}");
        }
    }) as u64;
    db.close().map_err(|e| e.to_string())?;
    match failed {
        0 => Ok(()),
        n => Err(format!("{} failed", kv::count(n, "statement"))),
    }
}

/// `platodb txn FILE [explain]` (chapter 18): requests from standard
/// input, one a line, each `sql STATEMENT` or a key-value request (`put
/// sessions 'Qa' 7 ts:...`), linked into one program and run as one
/// transaction: every request's writes are committed together, or, if
/// one fails, none is. With `explain`, the linked program is printed
/// instead. Lines that are empty or start with `--` are skipped.
pub fn txn(args: &[String]) -> Result<(), String> {
    let (path, explain) = match args {
        [path] => (path, false),
        [path, e] if e == "explain" => (path, true),
        _ => return Err("usage: platodb txn FILE [explain] < REQUESTS".into()),
    };
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| format!("standard input: {e}"))?;
    let reqs: Vec<Vec<String>> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("--"))
        .map(platodb::kv::words)
        .collect();
    let host = System::from_env()?;
    let db = Database::open_os(Path::new(path), options(), Box::new(host))
        .map_err(|e| format!("{path}: {e}"))?;
    if explain {
        let t = script::explain_txn(&db, &reqs).map_err(|e| e.to_string())?;
        print!("{t}");
        return db.close().map_err(|e| e.to_string());
    }
    let mut out = script::Out::default();
    let r = script::txn(&db, &reqs, &mut out);
    for l in &out.lines {
        println!("{l}");
    }
    let n = kv::count(reqs.len() as u64, "request");
    match r {
        Ok(()) => {
            let s = out.stats.unwrap_or_default();
            println!(
                "committed {n} as one transaction: {}, {}",
                kv::count(s.changes, "change"),
                kv::count(s.steps, "instruction")
            );
            db.close().map_err(|e| e.to_string())
        }
        Err(e) => {
            eprintln!("{e}");
            db.close().map_err(|e| e.to_string())?;
            Err(format!("rolled back: none of the {n} was written"))
        }
    }
}
