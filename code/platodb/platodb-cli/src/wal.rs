//! Chapter 6 on the command line: `platodb wal` lists the WAL's frames,
//! `platodb checkpoint` copies them into the database file, and `debug
//! commits` times one-row transactions.

use crate::inspect::{open, options, wal_line};
use crate::kv;
use crate::tree::{session_key, session_value, sessions};
use platodb_format::wal::{FRAME_LEN, FrameHeader, frame_offset};
use platodb_store::{OsVfs, Pager, StoreError, wal_path};
use std::path::Path;
use std::time::Instant;

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number '{s}'"))
}

/// `platodb wal FILE`: the WAL header, then one line per frame in the
/// file, valid or not, and where the scan at open stopped.
pub fn list(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: platodb wal FILE".into());
    };
    let pager = open(path)?;
    let (h, _, committed) = pager.wal_state();
    let r = pager.recovery().clone();
    println!(
        "{}: salt {:016x}; {}",
        wal_path(Path::new(path)).display(),
        h.salt,
        wal_line(&pager)
    );
    drop(pager);
    let bytes = std::fs::read(wal_path(Path::new(path)))
        .map_err(|e| format!("{path}-wal: {e}"))?;
    println!("frame   page  commit  salt              crc32c      state");
    let mut n = 0u32;
    loop {
        let off = frame_offset(n) as usize;
        if off + FRAME_LEN > bytes.len() {
            if off < bytes.len() {
                println!("{n:>5}  ({} bytes: cut short)", bytes.len() - off);
            }
            break;
        }
        let f =
            FrameHeader::decode(&bytes[off..]).map_err(|e| e.to_string())?;
        let state = if n < committed {
            "committed"
        } else if n < r.valid {
            "not committed"
        } else {
            "invalid"
        };
        println!(
            "{n:>5} {:>6} {:>7}  {:016x}  0x{:08x}  {state}",
            f.pgno, f.commit, f.salt, f.crc
        );
        n += 1;
    }
    Ok(())
}

/// `platodb checkpoint FILE`: copies the committed frames into the
/// database file and cuts the WAL to its header.
pub fn checkpoint(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: platodb checkpoint FILE".into());
    };
    let mut pager = open(path)?;
    let e = |e: StoreError| e.to_string();
    let copied = pager.checkpoint().map_err(e)?;
    let w = pager.wal_stats();
    pager.close().map_err(e)?;
    println!("{path}: {copied} pages copied, {} syncs", w.syncs);
    Ok(())
}

/// `debug commits FILE N [seed=S]`: N transactions of one put each, the
/// social app's sessions, timed. The only command in this book that
/// prints a time; what it measures depends on the machine and the disk.
pub fn commits(args: &[String]) -> Result<(), String> {
    let [path, n, rest @ ..] = args else {
        return Err("usage: platodb debug commits FILE N [seed=S]".into());
    };
    let n: u64 = num(n)?;
    let mut seed = 1;
    for a in rest {
        match a.split_once('=') {
            Some(("seed", v)) => seed = num(v)?,
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let rows = sessions(n, seed, false);
    let mut pager = Pager::open(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: {e}"))?;
    let e = |e: StoreError| e.to_string();
    let root = kv::tree(&pager, true)?.root();
    pager.commit().map_err(e)?;
    let before = pager.wal_stats();
    let start = Instant::now();
    for s in &rows {
        platodb_store::BTree::open(&pager, root)
            .put(&session_key(s), &session_value(s))
            .map_err(e)?;
        pager.commit().map_err(e)?;
    }
    let secs = start.elapsed().as_secs_f64();
    let w = pager.wal_stats();
    pager.close().map_err(e)?;
    let (frames, syncs) = (w.frames - before.frames, w.syncs - before.syncs);
    println!(
        "{n} commits in {secs:.3} s: {:.0} commits/s, {:.1} us each",
        n as f64 / secs,
        secs * 1e6 / n as f64
    );
    println!(
        "wal: {frames} frames ({:.2} per commit), {syncs} syncs, {} \
         checkpoints",
        frames as f64 / n as f64,
        w.checkpoints - before.checkpoints
    );
    Ok(())
}
