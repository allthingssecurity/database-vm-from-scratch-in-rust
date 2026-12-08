//! Chapter 24: a list-append history for Elle (Kingsbury and Alvaro,
//! VLDB 2020), checked offline by elle-cli. THREADS threads, each with
//! its own connection to one file on the real disk, run transactions of
//! one to four micro-operations: append a unique number to the list of
//! key k (`UPDATE ... SET v = v || ' 7'`) or read that list. Each
//! transaction is written to the history twice, as Jepsen does: when it
//! starts (`:invoke`) and when it ends (`:ok` with what the reads saw,
//! `:fail` when platodb refused it before COMMIT, so it surely did not
//! happen, or `:info` when COMMIT itself failed and nobody knows).
//! Elle infers from the lists which transaction saw which, builds the
//! dependency graph and looks for cycles: a cycle is an anomaly.
//!
//! `elle DIR THREADS TXNS SEED > history.edn`
use platodb::{Database, Options, Source, Value};
use platodb_conformance::sqlgen::Rng;
use platodb_store::OsVfs;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const KEYS: u64 = 8;

#[derive(Clone)]
enum Mop {
    Append(u64, u64),
    Read(u64, Option<Vec<u64>>),
}

fn edn(mops: &[Mop]) -> String {
    let parts: Vec<String> = mops
        .iter()
        .map(|m| match m {
            Mop::Append(k, x) => format!("[:append {k} {x}]"),
            Mop::Read(k, None) => format!("[:r {k} nil]"),
            Mop::Read(k, Some(l)) => {
                let l: Vec<String> = l.iter().map(u64::to_string).collect();
                format!("[:r {k} [{}]]", l.join(" "))
            }
        })
        .collect();
    format!("[{}]", parts.join(" "))
}

fn exec(db: &Database, sql: &str) -> Result<Vec<Vec<Value>>, String> {
    let code = |e: platodb::Error| e.code().unwrap_or("none").to_string();
    let mut st = db.prepare(Source::sql(sql)).map_err(code)?;
    let mut rows = Vec::new();
    while st.step().map_err(code)? {
        rows.push(st.row().to_vec());
    }
    Ok(rows)
}

struct History {
    lines: Vec<String>,
    start: Instant,
}

impl History {
    fn add(&mut self, process: usize, ty: &str, mops: &[Mop]) {
        let index = self.lines.len();
        let time = self.start.elapsed().as_nanos();
        self.lines.push(format!(
            "{{:index {index} :time {time} :process {process} :type :{ty} :f :txn :value {}}}",
            edn(mops)
        ));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, threads, txns, seed] = &args[..] else {
        eprintln!("usage: elle DIR THREADS TXNS SEED");
        std::process::exit(2);
    };
    let path = Path::new(dir).join("elle.db");
    let threads: usize = threads.parse().expect("threads");
    let txns: usize = txns.parse().expect("txns");
    let seed: u64 = seed.parse().expect("seed");
    let opts = Options {
        busy_timeout: Duration::from_millis(20),
        ..Options::default()
    };
    let host = || Box::new(platodb_conformance::HOST);
    {
        let db =
            Database::open_with(&OsVfs, &path, opts, host()).expect("open");
        exec(&db, "CREATE TABLE la (k int PRIMARY KEY, v text)")
            .expect("create");
        let rows: Vec<String> =
            (0..KEYS).map(|k| format!("({k}, '')")).collect();
        exec(&db, &format!("INSERT INTO la VALUES {}", rows.join(", ")))
            .expect("insert");
    }
    let next: Arc<Vec<AtomicU64>> =
        Arc::new((0..KEYS).map(|_| AtomicU64::new(1)).collect());
    let history = Arc::new(Mutex::new(History {
        lines: Vec::new(),
        start: Instant::now(),
    }));
    let tally = Arc::new(Mutex::new([0u64; 3]));
    let handles: Vec<_> = (0..threads)
        .map(|p| {
            let (path, opts, next, history, tally) = (
                path.clone(),
                opts,
                next.clone(),
                history.clone(),
                tally.clone(),
            );
            std::thread::spawn(move || {
                let db = Database::open_with(&OsVfs, &path, opts, host()).expect("open");
                let mut r = Rng(seed.wrapping_mul(31).wrapping_add(p as u64));
                for _ in 0..txns {
                    let n = 1 + r.below(4);
                    let mops: Vec<Mop> = (0..n)
                        .map(|_| {
                            let k = r.below(KEYS);
                            if r.below(2) == 0 {
                                Mop::Append(k, next[k as usize].fetch_add(1, Ordering::SeqCst))
                            } else {
                                Mop::Read(k, None)
                            }
                        })
                        .collect();
                    history.lock().expect("lock").add(p, "invoke", &mops);
                    let mut done = Vec::new();
                    let mut outcome = "ok";
                    let mut go = || -> Result<(), (bool, String)> {
                        exec(&db, "BEGIN").map_err(|e| (false, e))?;
                        for m in &mops {
                            match m {
                                Mop::Append(k, x) => {
                                    exec(
                                        &db,
                                        &format!("UPDATE la SET v = v || ' {x}' WHERE k = {k}"),
                                    )
                                    .map_err(|e| (false, e))?;
                                    done.push(m.clone());
                                }
                                Mop::Read(k, _) => {
                                    let rows = exec(&db, &format!("SELECT v FROM la WHERE k = {k}"))
                                        .map_err(|e| (false, e))?;
                                    let list = match &rows[..] {
                                        [row] => match &row[0] {
                                            Value::Text(s) => s
                                                .split_whitespace()
                                                .map(|x| x.parse().expect("a number"))
                                                .collect(),
                                            v => panic!("a list of the wrong type: {v:?}"),
                                        },
                                        _ => panic!("key {k}: {} rows", rows.len()),
                                    };
                                    done.push(Mop::Read(*k, Some(list)));
                                }
                            }
                        }
                        exec(&db, "COMMIT").map_err(|e| (true, e))?;
                        Ok(())
                    };
                    let result = go();
                    if let Err((at_commit, _)) = &result {
                        let _ = exec(&db, "ROLLBACK");
                        outcome = if *at_commit { "info" } else { "fail" };
                    }
                    let i = ["ok", "fail", "info"].iter().position(|o| *o == outcome).unwrap();
                    tally.lock().expect("lock")[i] += 1;
                    let mut h = history.lock().expect("lock");
                    match outcome {
                        "ok" => h.add(p, "ok", &done),
                        _ => h.add(p, outcome, &mops),
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("a thread");
    }
    let h = history.lock().expect("lock");
    let mut out = String::new();
    for l in &h.lines {
        writeln!(out, "{l}").expect("write");
    }
    print!("{out}");
    let t = tally.lock().expect("lock");
    eprintln!(
        "elle history: {threads} threads, {} transactions: {} ok, {} failed before COMMIT, {} unknown",
        threads * txns,
        t[0],
        t[1],
        t[2]
    );
}
