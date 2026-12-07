//! `platodb sql FILE [STATEMENTS]` (chapter 13): SQL statements on a
//! database file, from the argument or, without one, from standard
//! input. Each statement prints what the conformance suite's `sql/`
//! cases print: the result columns, the rows, and the counts, here with
//! the instructions the run took. An error is printed with psql's caret
//! under the place it is about, and the next statement runs anyway.

use crate::inspect::options;
use crate::kv;
use crate::vm::System;
use platodb::{Database, script};
use platodb_store::OsVfs;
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
    let db =
        Database::open_with(&OsVfs, Path::new(path), options(), Box::new(host))
            .map_err(|e| format!("{path}: {e}"))?;
    // Statements end at a `;` outside quotes; if the lexer cannot read
    // the text, it goes in whole, so the error is reported in place.
    let stmts: Vec<String> = match platodb_sql::split(&text) {
        Ok(s) => s.into_iter().map(|(_, t)| t.to_string()).collect(),
        Err(_) => vec![text.trim().to_string()],
    };
    let mut failed = 0;
    for st in &stmts {
        let mut out = script::Out::default();
        let r = script::sql(&db, st, &mut out);
        for l in &out.lines {
            println!("{l}");
        }
        match r {
            Ok(()) => {
                if let Some(s) = out.stats {
                    println!(
                        "{}, {}, {}",
                        kv::count(s.rows, "row"),
                        kv::count(s.changes, "change"),
                        kv::count(s.steps, "instruction")
                    );
                }
            }
            Err(e) => {
                failed += 1;
                eprintln!("{e}");
                if let Some(c) = e.caret(st) {
                    eprintln!("{c}");
                }
            }
        }
    }
    db.close().map_err(|e| e.to_string())?;
    match failed {
        0 => Ok(()),
        n => Err(format!("{} failed", kv::count(n, "statement"))),
    }
}
