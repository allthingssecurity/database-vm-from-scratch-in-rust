//! The kill -9 loop (chapter 6). `debug writer` runs transactions until it
//! is killed and prints a line after each commit returns; `debug crash`
//! starts it, kills it at a random moment, opens the file (which
//! recovers), and checks it: the tree is sound, every commit the writer
//! reported is there, at most one more, and the contents are exactly
//! those of a model that replays the same transactions.
//!
//! `Child::kill` is SIGKILL on Unix and TerminateProcess on Windows: the
//! process stops between any two instructions, and only what it handed
//! to the operating system survives. A power cut is chapter 8's.

use crate::inspect::options;
use crate::kv;
use platodb_format::{Value, key, row};
use platodb_store::check::check;
use platodb_store::{BTree, Cursor, OsVfs, Pager, Stop, StoreError};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// The key under which every transaction stores its own number.
fn txn_key() -> Vec<u8> {
    key::encode(&[Value::Text("txn".into())])
}

/// Transaction `i`: 1 to 30 puts and deletes over 3,000 integer keys,
/// one value in twenty long enough for overflow pages, and the number
/// `i` under the key 'txn'. A function of (seed, i) only, so the parent
/// can replay it.
fn txn(seed: u64, i: u64) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let mut r = seed ^ i.wrapping_mul(0x2545_f491_4f6c_dd1d);
    let n = 1 + splitmix(&mut r) % 30;
    let mut ops = Vec::new();
    for _ in 0..n {
        let k = key::encode(&[Value::Int((splitmix(&mut r) % 3000) as i64)]);
        let roll = splitmix(&mut r) % 100;
        let v = if roll < 15 {
            None
        } else if roll < 20 {
            let len = 2_000 + splitmix(&mut r) % 18_000;
            let b: Vec<u8> = (0..len).map(|j| (j ^ i) as u8).collect();
            Some(row::encode(&[Value::Int(i as i64), Value::Bytes(b)]))
        } else {
            let len = (splitmix(&mut r) % 100) as usize;
            let t: String = "abcdefghij".repeat(10)[..len].to_string();
            Some(row::encode(&[Value::Int(i as i64), Value::Text(t)]))
        };
        ops.push((k, v));
    }
    ops.push((txn_key(), Some(row::encode(&[Value::Int(i as i64)]))));
    ops
}

/// Every key and value in the tree, in key order.
type Contents = BTreeMap<Vec<u8>, Vec<u8>>;

const WRITER_FRAMES: usize = 32;
const WRITER_CHECKPOINT: u32 = 200;

/// `debug writer FILE seed=S from=I`: transactions I, I+1, ... forever.
/// After each commit returns it prints `commit I`; around a checkpoint it
/// prints `checkpoint` and `checkpointed`.
pub fn writer(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug writer FILE seed=S from=I".into());
    };
    let (mut seed, mut from) = (1u64, 1u64);
    for a in rest {
        match a.split_once('=') {
            Some(("seed", v)) => seed = num(v)?,
            Some(("from", v)) => from = num(v)?,
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let opts = platodb_store::Options {
        frames: WRITER_FRAMES,
        // This loop checkpoints itself, so it can say when.
        checkpoint_frames: u32::MAX,
        ..options()
    };
    let mut pager = Pager::open(&OsVfs, Path::new(path), opts)
        .map_err(|e| format!("{path}: {e}"))?;
    let e = |e: StoreError| e.to_string();
    for i in from.. {
        {
            let tree = kv::tree(&pager, true)?;
            for (k, v) in txn(seed, i) {
                match v {
                    Some(v) => tree.put(&k, &v).map_err(e)?,
                    None => tree.delete(&k).map_err(e)?,
                };
            }
        }
        pager.commit().map_err(e)?;
        println!("commit {i}");
        if pager.wal_state().2 >= WRITER_CHECKPOINT {
            println!("checkpoint");
            pager.checkpoint().map_err(e)?;
            println!("checkpointed");
        }
    }
    Ok(())
}

/// What the parent checks after each kill.
struct Verdict {
    txn: u64,
    stop: Stop,
    discarded: u32,
    keys: usize,
}

/// Opens the file (recovery), checks the tree and reads every key; the
/// number under 'txn' says which transaction was the last to commit.
fn inspect(path: &str) -> Result<(Verdict, Contents), String> {
    let pager = Pager::open(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: open after kill: {e}"))?;
    let r = pager.recovery().clone();
    let mut all = Contents::new();
    let root = pager.header().kv_root;
    if root != 0 {
        let report = check(&pager, &[root]);
        if let Some(p) = report.problems.first() {
            return Err(format!("{path}: check after kill: {p}"));
        }
        let tree = BTree::open(&pager, root);
        let mut c = Cursor::new(&tree);
        let e = |e: StoreError| e.to_string();
        c.first().map_err(e)?;
        while c.valid() {
            all.insert(c.key().to_vec(), c.value().map_err(e)?);
            c.next().map_err(e)?;
        }
    }
    let txn = match all.get(&txn_key()) {
        None => 0,
        Some(v) => match row::decode(v).map_err(|e| e.to_string())?[..] {
            [Value::Int(n)] => n as u64,
            _ => return Err("bad 'txn' value".into()),
        },
    };
    let v = Verdict {
        txn,
        stop: r.stop,
        discarded: r.valid - r.committed,
        keys: all.len(),
    };
    Ok((v, all))
}

fn stop_name(s: &Stop) -> &'static str {
    match s {
        Stop::NoHeader => "no header",
        Stop::BadHeader(_) => "bad header",
        Stop::End => "end of file",
        Stop::Short(_) => "frame cut short",
        Stop::Salt(_) => "old salt",
        Stop::Number(_) => "wrong frame number",
        Stop::Crc(_) => "crc chain broken",
        Stop::Page(_) => "damaged page",
    }
}

/// `debug crash FILE [kills=N seed=S max_ms=M verbose=yes]`: the loop.
pub fn crash(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug crash FILE [kills=N ...]".into());
    };
    let (mut kills, mut seed, mut max_ms, mut verbose) =
        (200u64, 1u64, 60, false);
    for a in rest {
        match a.split_once('=') {
            Some(("kills", v)) => kills = num(v)?,
            Some(("seed", v)) => seed = num(v)?,
            Some(("max_ms", v)) => max_ms = num::<u64>(v)?.max(1),
            Some(("verbose", v)) => verbose = v == "yes",
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut model = Contents::new();
    let (mut modelled, mut acked) = (0u64, 0u64);
    let mut r = seed;
    let mut stops: HashMap<&'static str, u64> = HashMap::new();
    let mut during: HashMap<&'static str, u64> = HashMap::new();
    let (mut ahead, mut discarded) = (0u64, 0u64);
    for kill in 1..=kills {
        let mut child = Command::new(&exe)
            .args(["debug", "writer", path])
            .arg(format!("seed={seed}"))
            .arg(format!("from={}", modelled + 1))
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
        let lines = lines.lock().expect("lock").clone();
        for l in &lines {
            if let Some(n) = l.strip_prefix("commit ") {
                acked = acked.max(num(n)?);
            }
        }
        let state = match lines.last().map(String::as_str) {
            None => "before its first commit",
            Some("checkpoint") => "in a checkpoint",
            Some(_) => "in a transaction",
        };
        *during.entry(state).or_default() += 1;
        let (v, contents) = inspect(path)?;
        // Every reported commit is there, and at most one more: the one
        // whose sync finished but whose line was never printed.
        if v.txn < acked || v.txn > acked + 1 {
            return Err(format!(
                "kill {kill}: file has transaction {}, writer reported {acked}",
                v.txn
            ));
        }
        ahead += (v.txn > acked) as u64;
        acked = v.txn;
        while modelled < v.txn {
            modelled += 1;
            for (k, val) in txn(seed, modelled) {
                match val {
                    Some(val) => model.insert(k, val),
                    None => model.remove(&k),
                };
            }
        }
        if contents != model {
            return Err(format!(
                "kill {kill}: contents differ from the model of transaction \
                 {modelled}"
            ));
        }
        *stops.entry(stop_name(&v.stop)).or_default() += 1;
        discarded += v.discarded as u64;
        if verbose {
            println!(
                "kill {kill:>4} after {ms:>2} ms {state:<24} txn {:>5}, {:>4} \
                 keys; scan stopped: {}; {} frames dropped",
                v.txn, v.keys, v.stop, v.discarded
            );
        }
    }
    println!(
        "{kills} kills, {acked} transactions, every reported commit present \
         and the contents equal to the model after each kill"
    );
    println!("commits on disk but not yet reported: {ahead}");
    println!("uncommitted frames dropped by recovery: {discarded}");
    let mut d: Vec<_> = during.into_iter().collect();
    d.sort();
    for (k, n) in d {
        println!("killed {k:<24} {n:>5}");
    }
    let mut s: Vec<_> = stops.into_iter().collect();
    s.sort();
    for (k, n) in s {
        println!("scan stopped at {k:<22} {n:>5}");
    }
    Ok(())
}
