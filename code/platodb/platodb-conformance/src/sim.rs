//! Chapter 24: a deterministic simulation. The whole database (SQL,
//! transactions, the pager, the WAL, checkpoints) runs on a disk made of
//! memory that fails on purpose: a read that fails, a read that lies, a
//! write that fails, a sync that fails as Linux's does,
//! and a power cut that keeps, loses or tears each write no sync made
//! durable (`FaultVfs`, chapters 4, 6 and 8). Nothing comes from the
//! clock or from threads: a seed decides every transaction, every
//! fault and every crash, so a failing round replays exactly, on any
//! machine, as FoundationDB's simulator does for a whole cluster.
//!
//! Each round lives three lives. A life opens the files a crash left
//! (recovery), checks them (every page, every index) and compares every
//! row with a model, a `BTreeMap` of the transactions that committed;
//! then it runs transactions with one fault armed until an error stops
//! it, and ends in a power cut. A commit that returned an error is in
//! doubt: the next life may find it or not, nothing else.

use platodb::{Database, Fixed, Options, Source, Value};
use platodb_store::{FaultVfs, MemVfs, Vfs};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::sqlgen::Rng;

/// The accounts: id -> (owner, balance). A note, never indexed, makes
/// some rows long enough for overflow pages; it is not modelled.
type Model = BTreeMap<i64, (String, i64)>;

/// The faults a life can have armed, one at a time.
pub const KINDS: [&str; 5] = [
    "read fails",
    "read lies",
    "write fails",
    "sync fails",
    "power cut only",
];

#[derive(Default)]
pub struct Tally {
    pub rounds: u64,
    pub lives: u64,
    pub commits: u64,
    /// Errors the armed faults caused, by kind and SQLSTATE.
    pub errors: BTreeMap<(&'static str, String), u64>,
    /// Lives that ran to the end without meeting their fault.
    pub unmet: u64,
    pub in_doubt_kept: u64,
    pub in_doubt_lost: u64,
    pub checked: u64,
    pub kept: u64,
    pub lost: u64,
    pub torn: u64,
    /// Broken promises: a panic, a lost commit, a failed check, a wrong
    /// answer. Each with its seed.
    pub bugs: Vec<String>,
}

fn host() -> Box<Fixed> {
    Box::new(Fixed {
        fuel: 10_000_000,
        ..crate::HOST
    })
}

fn code(e: &platodb::Error) -> String {
    match e.code() {
        Some(c) => c.to_string(),
        None => format!("none ({e})").chars().take(60).collect(),
    }
}

fn exec(db: &Database, sql: &str) -> Result<Vec<Vec<Value>>, platodb::Error> {
    let mut st = db.prepare(Source::sql(sql))?;
    let mut rows = Vec::new();
    while st.step()? {
        rows.push(st.row().to_vec());
    }
    Ok(rows)
}

/// Every account as the database holds it, through the primary key.
fn contents(db: &Database) -> Result<Model, String> {
    let rows = exec(db, "SELECT id, owner, balance FROM acct")
        .map_err(|e| e.to_string())?;
    let mut m = Model::new();
    for r in rows {
        match &r[..] {
            [Value::Int(id), Value::Text(o), Value::Int(b)] => {
                m.insert(*id, (o.clone(), *b));
            }
            other => {
                return Err(format!("a row of the wrong shape: {other:?}"));
            }
        }
    }
    Ok(m)
}

/// One transaction: SQL statements, and what it does to the model.
struct Txn {
    sql: Vec<String>,
    after: Model,
}

fn transaction(r: &mut Rng, m: &Model, next_id: &mut i64) -> Txn {
    let ids: Vec<i64> = m.keys().copied().collect();
    let mut after = m.clone();
    let pick = |r: &mut Rng| ids[r.below(ids.len() as u64) as usize];
    let owners = ["ana", "ben", "chen", "dia", "eve", "femi"];
    let sql = match r.below(10) {
        // A transfer: two statements, one transaction.
        0..=5 if ids.len() >= 2 => {
            let (a, b) = (pick(r), pick(r));
            let x = 1 + r.below(50) as i64;
            after.get_mut(&a).expect("a").1 -= x;
            after.get_mut(&b).expect("b").1 += x;
            vec![
                "BEGIN".into(),
                format!(
                    "UPDATE acct SET balance = balance - {x} WHERE id = {a}"
                ),
                format!(
                    "UPDATE acct SET balance = balance + {x} WHERE id = {b}"
                ),
                "COMMIT".into(),
            ]
        }
        // A new account, sometimes with a long owner name, so rows
        // need overflow pages.
        6 | 7 => {
            let id = *next_id;
            *next_id += 1;
            let o = owners[r.below(6) as usize];
            let note = if r.below(4) == 0 {
                "n".repeat(6000)
            } else {
                String::new()
            };
            after.insert(id, (o.to_string(), 100));
            vec![format!(
                "INSERT INTO acct VALUES ({id}, '{o}', 100, '{note}')"
            )]
        }
        // An owner changes: the index entry moves.
        8 if !ids.is_empty() => {
            let a = pick(r);
            let o = owners[r.below(6) as usize];
            after.get_mut(&a).expect("a").0 = o.to_string();
            vec![format!("UPDATE acct SET owner = '{o}' WHERE id = {a}")]
        }
        // An account closes.
        _ if !ids.is_empty() => {
            let a = pick(r);
            after.remove(&a);
            vec![format!("DELETE FROM acct WHERE id = {a}")]
        }
        _ => {
            let id = *next_id;
            *next_id += 1;
            after.insert(id, ("ana".into(), 100));
            vec![format!("INSERT INTO acct VALUES ({id}, 'ana', 100, '')")]
        }
    };
    Txn { sql, after }
}

/// Questions whose answers the model knows, asked through the index
/// as well as the table: a lying read must give an error, never a wrong
/// answer.
fn questions(db: &Database, m: &Model) -> Result<(), String> {
    let total: i64 = m.values().map(|v| v.1).sum();
    let ana = m.values().filter(|v| v.0 == "ana").count() as i64;
    let q = "SELECT count(*), sum(balance) FROM acct";
    match exec(db, q) {
        Ok(r) => {
            let want_sum = if m.is_empty() {
                Value::Null
            } else {
                Value::Int(total)
            };
            if r[0] != vec![Value::Int(m.len() as i64), want_sum] {
                return Err(format!(
                    "{q}: {:?}, the model says {} and {total}",
                    r[0],
                    m.len()
                ));
            }
        }
        Err(e) => return Err(format!("error {}", code(&e))),
    }
    let q = "SELECT count(*) FROM acct WHERE owner = 'ana'";
    match exec(db, q) {
        Ok(r) if r[0] == vec![Value::Int(ana)] => Ok(()),
        Ok(r) => Err(format!("{q}: {:?}, the model says {ana}", r[0])),
        Err(e) => Err(format!("error {}", code(&e))),
    }
}

/// Arms fault `kind` at one of the next `within` operations of its sort.
fn arm(vfs: &FaultVfs<MemVfs>, kind: usize, r: &mut Rng, within: u64) {
    let mut f = vfs.faults.lock().expect("lock");
    let (reads, writes, syncs) = (f.reads, f.writes, f.syncs);
    match kind {
        0 => f.fail_read = Some(reads + r.below(within)),
        1 => f.lying_read = Some(reads + r.below(within)),
        2 => f.fail_writes_after = Some(writes + r.below(within)),
        3 => f.fail_sync = Some(syncs + r.below(within / 4)),
        _ => {}
    }
}

fn disarm(vfs: &FaultVfs<MemVfs>) {
    let mut f = vfs.faults.lock().expect("lock");
    f.fail_read = None;
    f.lying_read = None;
}

/// One life: open, check, compare, then transactions with a fault
/// armed until an error, then a power cut. Returns the files the cut
/// left and the model after the commits that returned.
#[allow(clippy::too_many_arguments)]
fn life(
    disk: MemVfs,
    r: &mut Rng,
    model: &mut Model,
    doubt: &mut Option<Model>,
    next_id: &mut i64,
    kind: usize,
    t: &mut Tally,
    seed: u64,
) -> Result<MemVfs, String> {
    let path = Path::new("sim.db");
    let first = disk.open(path, false).is_err();
    // The check first, on the files as the crash left them.
    if !first {
        let opts = Options::default();
        let mut lines = Vec::new();
        platodb::script::check(&disk, path, "sim.db", opts, host(), &mut |l| {
            lines.push(l.to_string())
        })
        .map_err(|e| format!("platodb check: {e}: {lines:?}"))?;
        t.checked += 1;
    }
    let vfs = FaultVfs::new(disk);
    let opts = Options {
        frames: 4 + r.below(13) as usize,
        checkpoint_frames: 10 + r.below(60) as u32,
        ..Options::default()
    };
    // One time in two, a read fault waits in recovery itself: among the
    // first reads of the open, the database header, the WAL header, the
    // frames recovery scans.
    let at_open = kind < 2 && !first && r.below(2) == 0;
    if at_open {
        arm(&vfs, kind, r, 12);
    }
    let mut met = false;
    let db = match Database::open_with(&vfs, path, opts, host()) {
        Ok(db) => db,
        Err(e) if at_open => {
            *t.errors.entry((KINDS[kind], code(&e))).or_default() += 1;
            met = true;
            disarm(&vfs);
            Database::open_with(&vfs, path, opts, host())
                .map_err(|e| format!("open after a failed open: {e}"))?
        }
        Err(e) => return Err(format!("open after a crash: {e}")),
    };
    if first {
        for s in [
            "CREATE TABLE acct (id int PRIMARY KEY, owner text, balance int, \
             note text)",
            "CREATE INDEX acct_owner ON acct (owner, balance)",
        ] {
            exec(&db, s).map_err(|e| format!("{s}: {e}"))?;
        }
        let rows: Vec<String> = (1..=40)
            .map(|i| {
                format!("({i}, '{}', 100, '')", ["ana", "ben", "chen"][i % 3])
            })
            .collect();
        exec(&db, &format!("INSERT INTO acct VALUES {}", rows.join(", ")))
            .map_err(|e| e.to_string())?;
        *model = contents(&db)?;
        *next_id = 41;
    } else {
        // What recovery found: the model, or the model with the commit
        // that was in doubt. Nothing else. (A read fault still armed may
        // stop the reading itself, with an error: that is allowed.)
        let found = match contents(&db) {
            Err(e) if at_open && e.starts_with("error") => {
                let c = e[6..].split(':').next().unwrap_or("").to_string();
                *t.errors.entry((KINDS[kind], c)).or_default() += 1;
                drop(db);
                let (image, _) = vfs.crash_image(r.bits());
                return Ok(image);
            }
            other => other?,
        };
        if found == *model {
            if doubt.is_some() {
                t.in_doubt_lost += 1;
            }
        } else if doubt.as_ref() == Some(&found) {
            t.in_doubt_kept += 1;
            *model = found;
        } else {
            let missing: Vec<_> = model
                .iter()
                .filter(|(k, v)| found.get(k) != Some(v))
                .take(3)
                .collect();
            return Err(format!(
                "after recovery, {} accounts where the model has {}; first differences {missing:?}",
                found.len(),
                model.len()
            ));
        }
        questions(&db, model)?;
    }
    *doubt = None;
    // Arm the fault, at an operation the seed picks.
    if !at_open {
        arm(&vfs, kind, r, 40);
    }
    for _ in 0..30 {
        let tx = transaction(r, model, next_id);
        let mut failed = None;
        for (i, s) in tx.sql.iter().enumerate() {
            if let Err(e) = exec(&db, s) {
                failed = Some((i, e));
                break;
            }
        }
        match failed {
            None => {
                *model = tx.after;
                t.commits += 1;
                if let Err(e) = questions(&db, model) {
                    if e.starts_with("error") {
                        *t.errors
                            .entry((KINDS[kind], e[6..].to_string()))
                            .or_default() += 1;
                        met = true;
                        break;
                    }
                    return Err(format!(
                        "a wrong answer with the fault armed: {e}"
                    ));
                }
            }
            Some((i, e)) => {
                *t.errors.entry((KINDS[kind], code(&e))).or_default() += 1;
                met = true;
                // The last statement is the commit (a transfer's COMMIT,
                // or the single statement): its result is in doubt.
                if i == tx.sql.len() - 1 {
                    *doubt = Some(tx.after);
                }
                // The connection must refuse or recover, not panic.
                let _ = exec(&db, "ROLLBACK");
                let _ = exec(&db, "SELECT count(*) FROM acct");
                break;
            }
        }
    }
    if !met && kind < 4 {
        t.unmet += 1;
    }
    drop(db);
    let (image, c) = vfs.crash_image(r.bits());
    t.kept += c.kept;
    t.lost += c.lost;
    t.torn += c.torn;
    let _ = seed;
    Ok(image)
}

/// Rounds `first..first + rounds` of `seed`, three lives each, faults
/// in turn. A failing round replays alone with its number as `first`.
pub fn simulate(rounds: u64, seed: u64, first: u64) -> Tally {
    let mut t = Tally::default();
    for i in first..first + rounds {
        let round_seed = seed.wrapping_mul(1_000_003).wrapping_add(i);
        t.rounds += 1;
        let go = std::panic::AssertUnwindSafe(|| -> Result<(), String> {
            let mut r = Rng(round_seed);
            let mut disk = MemVfs::new();
            let mut model = Model::new();
            let mut doubt = None;
            let mut next_id = 0;
            for l in 0..3 {
                let kind = ((i * 3 + l) % KINDS.len() as u64) as usize;
                disk = life(
                    disk,
                    &mut r,
                    &mut model,
                    &mut doubt,
                    &mut next_id,
                    kind,
                    &mut t,
                    round_seed,
                )?;
                t.lives += 1;
            }
            // A last life with no fault: recovery, check, compare.
            let _ = life(
                disk,
                &mut r,
                &mut model,
                &mut doubt,
                &mut next_id,
                4,
                &mut t,
                round_seed,
            )?;
            Ok(())
        });
        match std::panic::catch_unwind(go) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                t.bugs.push(format!("round {i} (seed {round_seed}): {e}"))
            }
            Err(p) => {
                let msg = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                t.bugs.push(format!(
                    "round {i} (seed {round_seed}): panic: {msg}"
                ));
            }
        }
    }
    t
}

/// The tally as `--sim` prints it.
pub fn report(t: &Tally, seed: u64) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "simulation: seed {seed}, {} rounds, {} lives with a fault armed, {} commits",
        t.rounds, t.lives, t.commits
    )
    .unwrap();
    for k in &KINDS[..4] {
        let errs: Vec<String> = t
            .errors
            .iter()
            .filter(|((kind, _), _)| kind == k)
            .map(|((_, c), n)| format!("{c} {n}"))
            .collect();
        writeln!(
            out,
            "  {k:<12} errors: {}",
            if errs.is_empty() {
                "none".into()
            } else {
                errs.join(", ")
            }
        )
        .unwrap();
    }
    writeln!(out, "  lives whose fault never came: {}", t.unmet).unwrap();
    writeln!(
        out,
        "power cuts: unsynced writes kept {}, lost {}, torn {}",
        t.kept, t.lost, t.torn
    )
    .unwrap();
    writeln!(
        out,
        "after recovery: {} checks passed; commits in doubt found {}, not found {}",
        t.checked, t.in_doubt_kept, t.in_doubt_lost
    )
    .unwrap();
    writeln!(out, "broken promises: {}", t.bugs.len()).unwrap();
    for b in &t.bugs {
        writeln!(out, "  {b}").unwrap();
    }
    out
}
