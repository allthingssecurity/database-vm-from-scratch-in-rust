//! Chapter 24: a model-based test of transactions. Three connections
//! open one database file in a folder on the real disk (`OsVfs`, so the
//! locks are the operating system's, chapter 12). A seed interleaves
//! their statements, one at a time: BEGIN, a read, an increment,
//! COMMIT, ROLLBACK, or a statement alone (autocommit). Before each
//! statement runs, a model predicts its result: the rows, or the
//! SQLSTATE. The model is the whole of platodb's isolation promise in a
//! few dozen lines (spec 12.2 to 12.5):
//!
//! - a transaction reads one snapshot, taken by its first statement,
//!   plus its own writes;
//! - one writer at a time: a write while another connection's write
//!   transaction is open fails at once with 55P03 (no busy timeout);
//! - a write whose snapshot is older than the newest commit fails with
//!   40001, so no write is ever based on a stale read;
//! - after an error the block fails (25P02) until COMMIT or ROLLBACK,
//!   which then roll back;
//! - COMMIT makes the writes one new version, all at once.
//!
//! Every difference between the prediction and the answer is reported
//! with its seed and the statements so far.

use platodb::{Database, Options, Source, Value};
use platodb_store::OsVfs;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::sqlgen::Rng;

const KEYS: i64 = 4;
const CONNS: usize = 3;

type State = BTreeMap<i64, i64>;

#[derive(Clone, Debug)]
enum Conn {
    /// No block: each statement is its own transaction.
    Idle,
    /// BEGIN ran. `snap` is the version the first statement saw.
    Open { snap: Option<usize>, writes: State },
    /// An error ended the block's work; only COMMIT or ROLLBACK end it.
    Failed,
}

struct Model {
    versions: Vec<State>,
    writer: Option<usize>,
    conns: Vec<Conn>,
}

/// What a statement should give: rows as text, or a SQLSTATE.
type Answer = Result<Vec<String>, String>;

impl Model {
    fn latest(&self) -> usize {
        self.versions.len() - 1
    }

    fn read(&self, snap: usize, writes: &State, k: i64) -> i64 {
        *writes.get(&k).unwrap_or(&self.versions[snap][&k])
    }

    /// Predicts statement `op` of connection `c`, and moves to the state
    /// after it.
    fn step(&mut self, c: usize, op: &Op) -> Answer {
        let latest = self.latest();
        let state = self.conns[c].clone();
        match (op, state) {
            (Op::Begin, Conn::Idle) => {
                self.conns[c] = Conn::Open {
                    snap: None,
                    writes: State::new(),
                };
                Ok(vec![])
            }
            (Op::Begin, Conn::Open { .. }) => Ok(vec![]),
            (Op::Begin, Conn::Failed) => Err("25P02".into()),
            (Op::Commit, Conn::Open { writes, .. }) => {
                if self.writer == Some(c) {
                    let mut next = self.versions[latest].clone();
                    next.extend(writes);
                    self.versions.push(next);
                    self.writer = None;
                }
                self.conns[c] = Conn::Idle;
                Ok(vec![])
            }
            (Op::Commit | Op::Rollback, _) => {
                if self.writer == Some(c) {
                    self.writer = None;
                }
                self.conns[c] = Conn::Idle;
                Ok(vec![])
            }
            (_, Conn::Failed) => Err("25P02".into()),
            (Op::Read(k), Conn::Idle) => {
                Ok(vec![self.versions[latest][k].to_string()])
            }
            (Op::Read(k), Conn::Open { snap, writes }) => {
                let s = snap.unwrap_or(latest);
                let v = self.read(s, &writes, *k);
                self.conns[c] = Conn::Open {
                    snap: Some(s),
                    writes,
                };
                Ok(vec![v.to_string()])
            }
            (Op::Add(k, d), Conn::Idle) => {
                if self.writer.is_some() {
                    return Err("55P03".into());
                }
                let mut next = self.versions[latest].clone();
                *next.get_mut(k).expect("key") += d;
                self.versions.push(next);
                Ok(vec![])
            }
            (Op::Add(k, d), Conn::Open { snap, mut writes }) => {
                let fail = |m: &mut Model, code: &str| {
                    m.conns[c] = Conn::Failed;
                    Err(code.to_string())
                };
                if self.writer.is_some_and(|w| w != c) {
                    return fail(self, "55P03");
                }
                if snap.is_some_and(|s| s != latest) {
                    return fail(self, "40001");
                }
                self.writer = Some(c);
                let v = self.read(latest, &writes, *k) + d;
                writes.insert(*k, v);
                self.conns[c] = Conn::Open {
                    snap: Some(latest),
                    writes,
                };
                Ok(vec![])
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    Begin,
    Read(i64),
    Add(i64, i64),
    Commit,
    Rollback,
}

impl Op {
    fn sql(&self) -> String {
        match self {
            Op::Begin => "BEGIN".into(),
            Op::Read(k) => format!("SELECT v FROM cell WHERE k = {k}"),
            Op::Add(k, d) => {
                format!("UPDATE cell SET v = v + {d} WHERE k = {k}")
            }
            Op::Commit => "COMMIT".into(),
            Op::Rollback => "ROLLBACK".into(),
        }
    }
}

fn run(db: &Database, sql: &str) -> Answer {
    let code = |e: platodb::Error| e.code().unwrap_or("none").to_string();
    let mut st = db.prepare(Source::sql(sql)).map_err(code)?;
    let mut rows = Vec::new();
    while st.step().map_err(code)? {
        rows.push(
            st.row()
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join(" | "),
        );
    }
    Ok(rows)
}

#[derive(Default, Debug)]
pub struct Tally {
    pub rounds: u64,
    pub statements: u64,
    /// How many statements had each predicted outcome.
    pub outcomes: BTreeMap<String, u64>,
    pub commits: u64,
    pub differences: Vec<String>,
}

/// One round: a new database in `dir`, `steps` statements.
fn round(
    dir: &Path,
    seed: u64,
    steps: usize,
    t: &mut Tally,
) -> Result<(), String> {
    let path = dir.join(format!("model-{seed}.db"));
    let opts = Options::default();
    let host = || Box::new(crate::HOST);
    let first = Database::open_with(&OsVfs, &path, opts, host())
        .map_err(|e| e.to_string())?;
    let rows: Vec<String> = (0..KEYS).map(|k| format!("({k}, 0)")).collect();
    for s in [
        "CREATE TABLE cell (k int PRIMARY KEY, v int)".to_string(),
        format!("INSERT INTO cell VALUES {}", rows.join(", ")),
    ] {
        run(&first, &s).map_err(|e| format!("{s}: {e}"))?;
    }
    let mut conns = vec![first];
    for _ in 1..CONNS {
        conns.push(
            Database::open_with(&OsVfs, &path, opts, host())
                .map_err(|e| e.to_string())?,
        );
    }
    let mut m = Model {
        versions: vec![(0..KEYS).map(|k| (k, 0)).collect()],
        writer: None,
        conns: vec![Conn::Idle; CONNS],
    };
    let mut r = Rng(seed);
    let mut log = Vec::new();
    for _ in 0..steps {
        let c = r.below(CONNS as u64) as usize;
        let k = r.below(KEYS as u64) as i64;
        let op = match r.below(10) {
            0 | 1 => Op::Begin,
            2..=4 => Op::Read(k),
            5..=7 => Op::Add(k, 1 + r.below(9) as i64),
            8 => Op::Commit,
            _ => Op::Rollback,
        };
        let before = m.versions.len();
        let want = m.step(c, &op);
        let got = run(&conns[c], &op.sql());
        log.push(format!("c{c}: {} -> {got:?}", op.sql()));
        t.statements += 1;
        t.commits += (m.versions.len() - before) as u64;
        let what = match &want {
            Ok(rows) if rows.is_empty() => "ok".to_string(),
            Ok(_) => "rows".to_string(),
            Err(code) => code.clone(),
        };
        *t.outcomes.entry(what).or_default() += 1;
        if got != want {
            let tail = log[log.len().saturating_sub(8)..].join("\n    ");
            return Err(format!(
                "seed {seed}, statement {}: the model says {want:?}\n    {tail}",
                log.len()
            ));
        }
    }
    // The end: every connection rolls back; each sees the last version.
    for (c, db) in conns.iter().enumerate() {
        run(db, "ROLLBACK")?;
        m.step(c, &Op::Rollback).ok();
        let got = run(db, "SELECT k, v FROM cell")?;
        let want: Vec<String> = m.versions[m.latest()]
            .iter()
            .map(|(k, v)| format!("{k} | {v}"))
            .collect();
        if got != want {
            return Err(format!(
                "seed {seed}, at the end: {got:?}, model {want:?}"
            ));
        }
    }
    drop(conns);
    for p in [path.clone(), platodb_store::wal_path(&path)] {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// `rounds` rounds of `steps` statements in a new folder under `dir`.
pub fn check(dir: &Path, rounds: u64, seed: u64, steps: usize) -> Tally {
    let dir: PathBuf =
        dir.join(format!("platodb-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let mut t = Tally::default();
    for i in 0..rounds {
        t.rounds += 1;
        if let Err(e) = round(&dir, seed.wrapping_add(i), steps, &mut t) {
            t.differences.push(e);
            if t.differences.len() >= 3 {
                break;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    t
}
