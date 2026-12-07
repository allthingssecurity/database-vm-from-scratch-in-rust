//! Chapter 12 on the command line: keyspaces with schemas, the catalog,
//! and the key-value front end. Every command here goes through the
//! `platodb` library, the same calls a Rust program makes, and through
//! its text form (`platodb::script`), so the command line, the library
//! and the conformance suite run the same programs.
//!
//! ```text
//! platodb keyspace create FILE NAME key=TYPE,... [value=TYPE,...]
//! platodb keyspace drop FILE NAME
//! platodb keyspaces FILE
//! platodb catalog FILE                 the catalog's keys and rows
//! platodb kv get|put|del|scan FILE KEYSPACE ...
//! platodb explain FILE get|put|del|scan|batch KEYSPACE ...
//! ```

use crate::inspect::options;
use crate::kv;
use crate::vm::System;
use platodb::{Database, script};
use platodb_store::{OsVfs, catalog};
use std::path::Path;

fn open(path: &str) -> Result<Database, String> {
    let host = System::from_env()?;
    Database::open_with(&OsVfs, Path::new(path), options(), Box::new(host))
        .map_err(|e| format!("{path}: {e}"))
}

/// Runs one command of the text form on FILE and prints what it printed;
/// a run also gets chapter 9's line of counts.
fn command(path: &str, words: &[String]) -> Result<(), String> {
    let db = open(path)?;
    let out = script::command(&db, words, &|_| None);
    let close = db.close().map_err(|e| e.to_string());
    let out = out.map_err(|e| e.to_string())?;
    close?;
    for l in &out.lines {
        println!("{l}");
    }
    if let Some(s) = out.stats {
        println!(
            "{}, {}, {}",
            kv::count(s.rows, "row"),
            kv::count(s.changes, "change"),
            kv::count(s.steps, "instruction")
        );
    }
    Ok(())
}

/// Whether `platodb kv OP FILE X ...` is a request of the front end
/// (chapter 12) or chapter 5's form, whose X is a key: it is a request
/// if the file's catalog has a keyspace called X, or if OP is `batch`.
/// (`kv` and `catalog` have no schema, so they stay with chapter 5.)
pub fn names_keyspace(args: &[String]) -> bool {
    let [op, path, x, ..] = args else {
        return false;
    };
    if op == "batch" {
        return true;
    }
    if catalog::check_name(x).is_err()
        || x == catalog::KV
        || x == catalog::CATALOG
    {
        return false;
    }
    let Ok(mut pager) = kv::open(path) else {
        return false;
    };
    let found = pager.begin().is_ok()
        && matches!(catalog::lookup(&pager, x), Ok(Some(_)));
    let _ = pager.commit();
    let _ = pager.close();
    found
}

/// `platodb kv OP FILE KEYSPACE ...`: one request of the KV front end.
pub fn kv(args: &[String]) -> Result<(), String> {
    let [op, path, rest @ ..] = args else {
        return Err("usage: platodb kv OP FILE KEYSPACE ...".into());
    };
    let mut words = vec![op.clone()];
    words.extend_from_slice(rest);
    command(path, &words)
}

/// `platodb keyspace create|drop FILE ...`.
pub fn keyspace(args: &[String]) -> Result<(), String> {
    match args {
        [verb, path, rest @ ..] if verb == "create" || verb == "drop" => {
            let mut words = vec![verb.clone()];
            words.extend_from_slice(rest);
            command(path, &words)
        }
        _ => Err("usage: platodb keyspace create|drop FILE NAME ...".into()),
    }
}

/// `platodb keyspaces FILE`: every keyspace, its schema and its root.
pub fn keyspaces(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: platodb keyspaces FILE".into());
    };
    let db = open(path)?;
    let list = db.keyspaces().map_err(|e| e.to_string());
    db.close().map_err(|e| e.to_string())?;
    let list = list?;
    for ks in &list {
        println!("{}, root page {}", script::keyspace_line(ks), ks.root);
    }
    println!("{}", kv::count(list.len() as u64, "keyspace"));
    Ok(())
}

/// `platodb explain FILE REQUEST...`: the program a request compiles
/// to, in platodb assembly, as it will be verified and run.
pub fn explain(args: &[String]) -> Result<(), String> {
    let [path, req @ ..] = args else {
        return Err("usage: platodb explain FILE get|put|... KEYSPACE".into());
    };
    let mut words = vec!["explain".to_string()];
    words.extend_from_slice(req);
    command(path, &words)
}

/// `platodb catalog FILE`: the catalog tree as it is stored, key by key,
/// as `kv scan` shows chapter 5's tree.
pub fn dump(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: platodb catalog FILE".into());
    };
    let pager = kv::open(path)?;
    let e = |e: platodb_store::StoreError| e.to_string();
    pager.begin().map_err(e)?;
    let mut n = 0;
    if let Some(t) = catalog::tree(&pager) {
        let mut c = platodb_store::Cursor::new(&t);
        c.first().map_err(e)?;
        while c.valid() {
            let v = c.value().map_err(e)?;
            // A keyspace's entry in full (chapter 13: a table's has its
            // definition); a stored program, shortened.
            let program =
                c.key() > catalog::entry_key("program", "").as_slice();
            let shown = if program {
                kv::show_short(&v)
            } else {
                kv::show_value(&v)
            };
            println!("{} => {shown}", kv::show_key(c.key()));
            n += 1;
            c.next().map_err(e)?;
        }
    }
    let mut pager = pager;
    pager.commit().map_err(e)?;
    pager.close().map_err(e)?;
    println!("{}", kv::count(n, "key"));
    Ok(())
}
