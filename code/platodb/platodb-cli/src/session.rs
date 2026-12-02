//! `platodb session FILE [busy=MS]`: one connection that reads commands
//! from standard input, one per line, and prints exactly one line for
//! each (chapter 7). Two of them, in two terminals or started by a
//! program, are two transactions on one file. Keys and values are
//! integers, so the same steps can be written in SQL for SQLite.
//!
//! ```text
//! begin | begin write | commit | rollback
//! get K | put K V | del K | scan [mod=N]   (values divisible by N)
//! state | checkpoint
//! ```

use crate::inspect::options;
use platodb_format::{Value, key, row};
use platodb_store::{Connection, OsVfs, StoreError, Txn};
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

fn int(s: &str) -> Result<i64, String> {
    s.parse().map_err(|_| format!("'{s}' is not an integer"))
}

fn k(n: i64) -> Vec<u8> {
    key::encode(&[Value::Int(n)])
}

fn show(pairs: &[(Vec<u8>, Vec<u8>)], m: Option<i64>) -> String {
    let mut out = Vec::new();
    for (kb, vb) in pairs {
        let (Ok(kk), Ok(vv)) = (key::decode(kb), row::decode(vb)) else {
            continue;
        };
        let (Some((Value::Int(a), _)), [Value::Int(b)]) = (kk.first(), &vv[..])
        else {
            continue;
        };
        if m.is_none_or(|m| m != 0 && b % m == 0) {
            out.push(format!("{a} = {b}"));
        }
    }
    if out.is_empty() {
        "(none)".to_string()
    } else {
        out.join(", ")
    }
}

/// One command; `Err` is a line for the user (bad input), a store error
/// is printed with its SQLSTATE.
fn step(c: &mut Connection, line: &str) -> Result<String, String> {
    let e = |e: StoreError| match e.sqlstate() {
        Some(code) => format!("error {code}: {e}"),
        None => format!("error: {e}"),
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    Ok(match words[..] {
        ["begin"] => c.begin().map(|()| "ok".into()).unwrap_or_else(e),
        ["begin", "write"] => {
            c.begin_write().map(|()| "ok".into()).unwrap_or_else(e)
        }
        ["commit"] => c.commit().map(|()| "ok".into()).unwrap_or_else(e),
        ["rollback"] => c.rollback().map(|()| "ok".into()).unwrap_or_else(e),
        ["get", key] => {
            let n = int(key)?;
            match c.get(&k(n)) {
                Ok(Some(v)) => show(&[(k(n), v)], None),
                Ok(None) => format!("{n}: none"),
                Err(x) => e(x),
            }
        }
        ["put", key, val] => {
            let v = row::encode(&[Value::Int(int(val)?)]);
            c.put(&k(int(key)?), &v)
                .map(|()| "ok".into())
                .unwrap_or_else(e)
        }
        ["del", key] => match c.delete(&k(int(key)?)) {
            Ok(true) => "ok".into(),
            Ok(false) => "ok (not found)".into(),
            Err(x) => e(x),
        },
        ["scan"] => c.scan().map(|p| show(&p, None)).unwrap_or_else(e),
        ["scan", m] => {
            let m = match m.strip_prefix("mod=") {
                Some(m) => int(m)?,
                None => return Err(format!("unknown scan setting '{m}'")),
            };
            c.scan().map(|p| show(&p, Some(m))).unwrap_or_else(e)
        }
        ["state"] => state(c),
        ["checkpoint"] => match c.pager_mut().checkpoint() {
            Ok(n) => {
                format!(
                    "copied {}; {}",
                    crate::kv::count(n as u64, "page"),
                    state(c)
                )
            }
            Err(x) => e(x),
        },
        _ => return Err(format!("unknown command '{line}'")),
    })
}

/// Where the connection stands, and what it knows of the WAL.
fn state(c: &Connection) -> String {
    let count = |n: u32, w| crate::kv::count(n as u64, w);
    let p = c.pager();
    let (h, _, committed) = p.wal_state();
    let txn = match p.txn() {
        Txn::None => "no transaction".to_string(),
        Txn::Read => {
            format!("reading a snapshot of {}", count(p.snapshot(), "frame"))
        }
        Txn::Write => "writing".to_string(),
    };
    format!(
        "{txn}; wal seq {}, {} committed",
        h.seq,
        count(committed, "frame")
    )
}

pub fn run(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb session FILE [busy=MS]".into());
    };
    let mut o = options();
    for a in rest {
        match a.split_once('=') {
            Some(("busy", ms)) => {
                o.busy_timeout = Duration::from_millis(int(ms)? as u64)
            }
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let mut c = Connection::open(&OsVfs, Path::new(path), o)
        .map_err(|e| format!("{path}: {e}"))?;
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let out = step(&mut c, line).unwrap_or_else(|m| format!("error: {m}"));
        // One line per command, flushed: a program reading our output
        // waits for exactly this line.
        let mut o = stdout.lock();
        writeln!(o, "{out}").map_err(|e| e.to_string())?;
        o.flush().map_err(|e| e.to_string())?;
    }
    c.close().map_err(|e| e.to_string())
}
