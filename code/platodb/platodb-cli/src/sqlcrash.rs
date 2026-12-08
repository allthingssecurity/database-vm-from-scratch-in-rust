//! Chapter 14's kill -9 loop: chapter 6's, with SQL statements on a
//! table with two indexes instead of puts on one tree. A statement that
//! writes a row writes its index entries in the same transaction, so a
//! kill at any moment must leave every index in step with its table.
//!
//! `debug sqlwriter FILE seed=S from=I` runs statement I, I+1, ... until
//! it is killed, and prints `commit I` after each returns (a statement
//! that fails, a duplicate key, is a statement too: it changes nothing).
//! `debug sqlcrash FILE [kills=N seed=S max_ms=M]` starts it, kills it at
//! a random moment, opens the file (which recovers), checks the trees,
//! checks every index against its table (`platodb check`'s check), and
//! compares the table with a model: the same statements run on a
//! database in memory, either up to the last one reported or one more.
//!
//! Chapter 19: with `layout=columnar` the table keeps a column copy, which
//! each statement writes in its transaction too; the check after each
//! kill compares the copy with the table as well.

use crate::inspect::options;
use platodb::{Database, script};
use platodb_store::{MemVfs, OsVfs, Pager};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn layout(v: &str) -> Result<bool, String> {
    match v {
        "rows" => Ok(false),
        "columnar" => Ok(true),
        _ => Err(format!("layout is rows or columnar, not '{v}'")),
    }
}

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number '{s}'"))
}

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Statement `i` of the writer with `seed`: first the table and its two
/// indexes, then inserts, updates (some of an indexed column, some of
/// the key) and deletes. A function of (seed, i) only, so the parent can
/// replay it.
pub fn statement(seed: u64, i: u64, columnar: bool) -> String {
    match i {
        1 if columnar => {
            return "CREATE TABLE t (id int PRIMARY KEY, a int NOT NULL, b \
                    text) WITH (layout = columnar)"
                .into();
        }
        1 => {
            return "CREATE TABLE t (id int PRIMARY KEY, a int NOT NULL, b \
                    text)"
                .into();
        }
        2 => return "CREATE INDEX t_a ON t (a)".into(),
        3 => return "CREATE UNIQUE INDEX t_b ON t (b)".into(),
        _ => {}
    }
    let mut r = seed ^ i.wrapping_mul(0x2545_f491_4f6c_dd1d);
    let mut n = |m: u64| splitmix(&mut r) % m;
    let b = |n: &mut dyn FnMut(u64) -> u64| match n(10) {
        0 => "NULL".to_string(),
        _ => {
            let pad = "x".repeat(n(200) as usize);
            format!("'{pad}{}'", n(5000))
        }
    };
    // Chapter 19: with a column copy, inserts of up to 60 rows whose
    // keys no earlier statement used (61 per statement), so the table
    // outgrows a group of 1,024 rows and groups split while the writer
    // is killed.
    let (keys, batch) = if columnar { (61 * i, 60) } else { (400, 5) };
    let mut fresh = 0;
    let mut key = |n: &mut dyn FnMut(u64) -> u64| {
        if columnar {
            fresh += 1;
            61 * i + fresh
        } else {
            n(400)
        }
    };
    match n(100) {
        0..40 => {
            let rows: Vec<String> = (0..1 + n(batch))
                .map(|_| {
                    let k = key(&mut n);
                    format!("({k}, {}, {})", n(40), b(&mut n))
                })
                .collect();
            format!("INSERT INTO t VALUES {}", rows.join(", "))
        }
        40..60 => format!("UPDATE t SET a = {} WHERE a = {}", n(40), n(40)),
        60..70 => {
            format!("UPDATE t SET b = {} WHERE id = {}", b(&mut n), n(keys))
        }
        70..75 => format!("UPDATE t SET id = id + 1 WHERE a = {}", n(40)),
        75..85 => format!("DELETE FROM t WHERE a = {}", n(40)),
        85..95 => {
            let k = n(keys);
            format!("DELETE FROM t WHERE id BETWEEN {k} AND {}", k + 10)
        }
        _ => format!("UPDATE t SET b = NULL WHERE a = {}", n(40)),
    }
}

/// `debug sqlwriter FILE seed=S from=I`.
pub fn writer(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug sqlwriter FILE seed=S from=I".into());
    };
    let (mut seed, mut from, mut columnar) = (1u64, 1u64, false);
    for a in rest {
        match a.split_once('=') {
            Some(("seed", v)) => seed = num(v)?,
            Some(("from", v)) => from = num(v)?,
            Some(("layout", v)) => columnar = layout(v)?,
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let opts = platodb_store::Options {
        frames: 32,
        ..options()
    };
    let db = Database::open_os(
        Path::new(path),
        opts,
        Box::new(crate::vm::System::from_env()?),
    )
    .map_err(|e| format!("{path}: {e}"))?;
    // Until it is killed.
    let mut i = from;
    loop {
        let mut out = script::Out::default();
        // An error is an outcome like any other: the model meets it too.
        let _ = script::sql(&db, &statement(seed, i, columnar), &mut out);
        println!("commit {i}");
        i += 1;
    }
}

/// The table's rows as `SELECT *` prints them, or the error.
fn rows(db: &Database) -> Vec<String> {
    let mut out = script::Out::default();
    match script::sql(db, "SELECT * FROM t", &mut out) {
        Ok(()) => out.lines,
        Err(e) => vec![e.to_string()],
    }
}

/// Opens the file (recovery), checks its trees and its indexes, and
/// returns the rows of the table.
fn inspect(path: &str) -> Result<(Vec<String>, usize), String> {
    let pager = Pager::open(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: open: {e}"))?;
    let roots =
        platodb_store::catalog::roots(&pager).map_err(|e| e.to_string())?;
    let r = platodb_store::check::check(&pager, &roots);
    if let Some(p) = r.problems.first() {
        return Err(format!("{path}: check: {p}"));
    }
    pager.close().map_err(|e| e.to_string())?;
    let db = Database::open_with(
        &OsVfs,
        Path::new(path),
        options(),
        Box::new(crate::vm::System::from_env()?),
    )
    .map_err(|e| format!("{path}: {e}"))?;
    let lines = db.check_indexes().map_err(|e| e.to_string())?;
    if let Some((l, _)) = lines.iter().find(|l| !l.1) {
        return Err(format!("{path}: {l}"));
    }
    let all = rows(&db);
    db.close().map_err(|e| e.to_string())?;
    Ok((all, lines.len()))
}

/// `debug sqlcrash FILE [kills=N seed=S max_ms=M]`: the loop.
pub fn crash(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug sqlcrash FILE [kills=N ...]".into());
    };
    let (mut kills, mut seed, mut max_ms) = (100u64, 1u64, 200);
    let mut columnar = false;
    for a in rest {
        match a.split_once('=') {
            Some(("kills", v)) => kills = num(v)?,
            Some(("layout", v)) => columnar = layout(v)?,
            Some(("seed", v)) => seed = num(v)?,
            Some(("max_ms", v)) => max_ms = num::<u64>(v)?.max(1),
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let vfs = MemVfs::new();
    let model = Database::open_with(
        &vfs,
        Path::new("model.db"),
        platodb_store::Options::default(),
        Box::new(crate::vm::System::from_env()?),
    )
    .map_err(|e| e.to_string())?;
    let (mut modelled, mut acked) = (0u64, 0u64);
    let (mut ahead, mut indexes, mut most) = (0u64, 0usize, 0usize);
    let mut r = seed;
    for kill in 1..=kills {
        let mut child = Command::new(&exe)
            .args(["debug", "sqlwriter", path])
            .arg(format!("seed={seed}"))
            .arg(format!("from={}", modelled + 1))
            .arg(if columnar {
                "layout=columnar"
            } else {
                "layout=rows"
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start the writer: {e}"))?;
        let out = child.stdout.take().expect("piped");
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = lines.clone();
        let reader = std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                sink.lock().expect("lock").push(l);
            }
        });
        let ms = 1 + splitmix(&mut r) % max_ms;
        std::thread::sleep(Duration::from_millis(ms));
        child.kill().map_err(|e| e.to_string())?;
        child.wait().map_err(|e| e.to_string())?;
        reader.join().map_err(|_| "reader thread")?;
        for l in lines.lock().expect("lock").iter() {
            if let Some(n) = l.strip_prefix("commit ") {
                acked = acked.max(num(n)?);
            }
        }
        let (on_disk, n) = inspect(path)?;
        indexes = n;
        most = most.max(on_disk.len().saturating_sub(1));
        // Every statement reported is there, and at most one more: the
        // one whose commit finished but whose line was never printed.
        while modelled < acked {
            modelled += 1;
            let mut o = script::Out::default();
            let _ = script::sql(
                &model,
                &statement(seed, modelled, columnar),
                &mut o,
            );
        }
        if rows(&model) != on_disk {
            modelled += 1;
            let mut o = script::Out::default();
            let _ = script::sql(
                &model,
                &statement(seed, modelled, columnar),
                &mut o,
            );
            if rows(&model) != on_disk {
                return Err(format!(
                    "kill {kill}: the table is neither the model after \
                     statement {acked} nor after {modelled}"
                ));
            }
            ahead += 1;
            acked = modelled;
        }
    }
    model.close().map_err(|e| e.to_string())?;
    // Chapter 19: the copy's line is one of `check_indexes`'s too.
    let (indexes, copy) = match columnar {
        true => (indexes.saturating_sub(1), " and its column copy"),
        false => (indexes, ""),
    };
    println!(
        "{kills} kills, {acked} statements, every reported statement present, \
         the table equal to the model and {indexes} indexes{copy} in step \
         with it after each kill"
    );
    println!("statements on disk but not yet reported: {ahead}");
    println!("most rows in the table at a kill: {most}");
    Ok(())
}
