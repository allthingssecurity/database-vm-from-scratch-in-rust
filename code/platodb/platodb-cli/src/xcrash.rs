//! Chapter 18's kill -9 loop: chapter 14's, with transactions that write
//! four data models at once. Transaction `i` signs up user 1000 + i: a
//! row of `users`, two edges of the graph `social` (rows of `follows`,
//! with their entries in the index `follows_dst`), a document of the
//! collection `profiles`, and a session in the key-value spaces
//! `sessions` and `user_sessions`: three SQL statements and two
//! key-value requests, linked into one program (`platodb txn`). Every
//! seventh fails on purpose at its third request (a profile that
//! exists), so none of its five writes may stay.
//!
//! `debug xwriter FILE from=I` runs transaction I, I+1, ... until it is
//! killed, printing `commit I` after each returns (a transaction that
//! failed is an outcome too). `debug xcrash FILE [kills=N seed=S
//! max_ms=M]` makes the file, starts the writer, kills it at a random
//! moment, runs `platodb check FILE` (recovery, every tree, every index
//! against its table), and counts what each model holds: the counts must
//! be those after the last transaction reported, or after one more.

use crate::inspect::options;
use platodb::{Database, Source, Value, kv::words, script};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number '{s}'"))
}

fn splitmix(state: &mut u64) -> u64 {
    platodb_vm::host::splitmix64(state)
}

/// Users 1 to 20 exist before the loop; new users follow two of them.
const SEED_USERS: u64 = 20;
const CITIES: [&str; 4] = ["Pune", "Lisbon", "Osaka", "Cork"];

/// The file before the first transaction: the four models, empty but
/// for twenty users to follow.
const SETUP: &[&str] = &[
    "CREATE TABLE users (id int PRIMARY KEY, name text, city text)",
    "CREATE TABLE follows (src int, dst int, since timestamp, \
     PRIMARY KEY (src, dst))",
    "CREATE COLLECTION profiles",
    "CREATE GRAPH social EDGE follows FROM users TO users",
];

/// Transaction `i`: its five requests, as `platodb txn` reads them.
pub fn transaction(i: u64) -> Vec<String> {
    let u = 1000 + i;
    let mut r = i.wrapping_mul(0x2545_f491_4f6c_dd1d);
    let a = 1 + splitmix(&mut r) % SEED_USERS;
    let b = 1 + (a + splitmix(&mut r) % (SEED_USERS - 1)) % SEED_USERS;
    let city = CITIES[(splitmix(&mut r) % 4) as usize];
    let since = "'2026-12-07 09:00:00'";
    // Every seventh writes a profile that is there already: 23505.
    let doc = if i.is_multiple_of(7) { u - 1 } else { u };
    vec![
        format!("sql INSERT INTO users VALUES ({u}, 'user{u}', '{city}')"),
        format!(
            "sql INSERT INTO follows VALUES ({u}, {a}, {since}), \
             ({u}, {b}, {since})"
        ),
        format!(
            "sql INSERT INTO profiles VALUES ({doc}, \
             '{{\"bio\": \"user {u} from {city}\", \"tx\": {i}}}')"
        ),
        format!("put sessions 'tok{u}' {u} ts:1796688000000000"),
        format!("put user_sessions {u} 'tok{u}'"),
    ]
}

/// The file with its four models and twenty users.
fn setup(path: &str) -> Result<(), String> {
    let db = open(path)?;
    let mut out = script::Out::default();
    for s in SETUP {
        script::sql(&db, s, &mut out).map_err(|e| e.to_string())?;
    }
    let users: Vec<String> = (1..=SEED_USERS)
        .map(|u| format!("({u}, 'user{u}', 'Pune')"))
        .collect();
    let ins = format!("INSERT INTO users VALUES {}", users.join(", "));
    script::sql(&db, &ins, &mut out).map_err(|e| e.to_string())?;
    db.create_keyspace(
        "sessions",
        &[platodb::Type::Text],
        &[platodb::Type::Int, platodb::Type::Timestamp],
    )
    .map_err(|e| e.to_string())?;
    db.create_keyspace(
        "user_sessions",
        &[platodb::Type::Int, platodb::Type::Text],
        &[],
    )
    .map_err(|e| e.to_string())?;
    db.close().map_err(|e| e.to_string())
}

fn open(path: &str) -> Result<Database, String> {
    let opts = platodb_store::Options {
        frames: 32,
        ..options()
    };
    Database::open_os(
        Path::new(path),
        opts,
        Box::new(crate::vm::System::from_env()?),
    )
    .map_err(|e| format!("{path}: {e}"))
}

/// `debug xwriter FILE from=I`.
pub fn writer(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug xwriter FILE from=I".into());
    };
    let mut from = 1u64;
    for a in rest {
        match a.split_once('=') {
            Some(("from", v)) => from = num(v)?,
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let db = open(path)?;
    let mut i = from;
    loop {
        let reqs: Vec<Vec<String>> =
            transaction(i).iter().map(|l| words(l)).collect();
        let mut out = script::Out::default();
        // A failed transaction is an outcome like any other.
        let _ = script::txn(&db, &reqs, &mut out);
        println!("commit {i}");
        i += 1;
    }
}

/// What each model holds: new users, their follows, profiles, sessions
/// both ways, and the highest new user.
type Counts = [i64; 6];

fn counts(path: &str) -> Result<Counts, String> {
    let db = open(path)?;
    let one = |sql: &str| -> Result<i64, String> {
        let mut st = db.prepare(Source::sql(sql)).map_err(|e| e.to_string())?;
        st.step().map_err(|e| e.to_string())?;
        Ok(match st.column(0) {
            Value::Int(n) => *n,
            _ => 0,
        })
    };
    let n = [
        one("SELECT count(*) FROM users WHERE id > 1000")?,
        one("SELECT count(*) FROM follows WHERE src > 1000")?,
        one("SELECT count(*) FROM profiles WHERE id > 1000")?,
        kv_count(&db, "sessions")?,
        kv_count(&db, "user_sessions")?,
        one("SELECT max(id) FROM users")?,
    ];
    db.close().map_err(|e| e.to_string())?;
    Ok(n)
}

fn kv_count(db: &Database, ks: &str) -> Result<i64, String> {
    let mut n = 0;
    db.exec(platodb::Kv::scan(ks), &[], |_| n += 1)
        .map_err(|e| e.to_string())?;
    Ok(n)
}

/// The counts after transactions 1 to `i`: every seventh changed
/// nothing.
fn model(i: u64) -> Counts {
    let ok = (1..=i).filter(|k| !k.is_multiple_of(7)).count() as i64;
    let last = (1..=i).rev().find(|k| !k.is_multiple_of(7));
    [
        ok,
        2 * ok,
        ok,
        ok,
        ok,
        last.map_or(SEED_USERS as i64, |k| 1000 + k as i64),
    ]
}

/// `debug xcrash FILE [kills=N seed=S max_ms=M]`: the loop.
pub fn crash(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug xcrash FILE [kills=N ...]".into());
    };
    let (mut kills, mut seed, mut max_ms) = (100u64, 1u64, 200);
    for a in rest {
        match a.split_once('=') {
            Some(("kills", v)) => kills = num(v)?,
            Some(("seed", v)) => seed = num(v)?,
            Some(("max_ms", v)) => max_ms = num::<u64>(v)?.max(1),
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    if Path::new(path).exists() {
        return Err(format!("{path}: exists; the loop makes its own file"));
    }
    setup(path)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (mut acked, mut ahead, mut most) = (0u64, 0u64, 0i64);
    let mut r = seed;
    for kill in 1..=kills {
        let mut child = Command::new(&exe)
            .args(["debug", "xwriter", path])
            .arg(format!("from={}", acked + 1))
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
        // `platodb check FILE`, as a reader would run it: recovery, then
        // every page and tree, then every index against its table.
        let check = Command::new(&exe)
            .args(["check", path])
            .output()
            .map_err(|e| e.to_string())?;
        if !check.status.success() {
            return Err(format!(
                "kill {kill}: platodb check failed:\n{}{}",
                String::from_utf8_lossy(&check.stdout),
                String::from_utf8_lossy(&check.stderr)
            ));
        }
        let got = counts(path)?;
        most = most.max(got[0]);
        // Every transaction reported is there, with all of its writes,
        // and at most one more: the one whose commit finished but whose
        // line was never printed.
        if got != model(acked) {
            if got == model(acked + 1) {
                acked += 1;
                ahead += 1;
            } else {
                return Err(format!(
                    "kill {kill}: users, follows, profiles, sessions, \
                     user_sessions, max id = {got:?}: neither {:?} (after \
                     transaction {acked}) nor {:?}",
                    model(acked),
                    model(acked + 1)
                ));
            }
        }
    }
    let failed = acked / 7;
    println!(
        "{kills} kills, {acked} transactions ({failed} failed on purpose), \
         platodb check clean after each kill"
    );
    println!(
        "after each kill, every reported transaction had all five writes \
         (a user, two follows, a profile, a session both ways) and every \
         failed one none"
    );
    println!("transactions on disk but not yet reported: {ahead}");
    println!("most new users in the file at a kill: {most}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_skips_every_seventh() {
        assert_eq!(model(0), [0, 0, 0, 0, 0, 20]);
        assert_eq!(model(6), [6, 12, 6, 6, 6, 1006]);
        assert_eq!(model(7), [6, 12, 6, 6, 6, 1006]);
        assert_eq!(model(8), [7, 14, 7, 7, 7, 1008]);
        let t = transaction(7);
        assert!(t[2].contains("VALUES (1006,"));
    }
}
