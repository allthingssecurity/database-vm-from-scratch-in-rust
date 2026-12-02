//! Crashes on the fault-injecting Vfs (spec 4.10). Transactions run until
//! a simulated crash; the files are then what a disk could hold: what the
//! last sync of each file made durable, plus any subset of the later
//! writes, some of them torn into a mix of old and new 512-byte sectors.
//! Recovery must give exactly the state of the last commit that returned,
//! or of the one that was in flight. Each round crashes three times in a
//! row, so later writers run over the leftovers of earlier crashes.
//!
//! Everything comes from seeds, so the counts printed are the same on
//! every machine. PLATODB_CRASHES sets the number of rounds (default 100).
use platodb_store::check::check;
use platodb_store::{
    BTree, CrashCounts, Cursor, FaultVfs, MemVfs, Options, Pager, Stop,
};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

type Model = BTreeMap<Vec<u8>, Vec<u8>>;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn opts(r: &mut Rng) -> Options {
    Options {
        frames: 4 + r.below(12) as usize,
        checkpoint_frames: 10 + r.below(60) as u32,
        ..Options::default()
    }
}

/// The tree's contents, or why the file is not sound.
fn contents(pager: &Pager) -> Result<Model, String> {
    let root = pager.header().kv_root;
    let mut m = Model::new();
    if root == 0 {
        return Ok(m);
    }
    if let Some(p) = check(pager, &[root]).problems.first() {
        return Err(p.to_string());
    }
    let tree = BTree::open(pager, root);
    let mut c = Cursor::new(&tree);
    c.first().map_err(|e| e.to_string())?;
    while c.valid() {
        m.insert(c.key().to_vec(), c.value().map_err(|e| e.to_string())?);
        c.next().map_err(|e| e.to_string())?;
    }
    Ok(m)
}

/// Runs transactions until the Vfs crashes. Returns the state of the
/// last commit that returned and, if a commit was in flight, its state.
fn run_until_crash(
    vfs: &FaultVfs<MemVfs>,
    path: &Path,
    start: &Model,
    r: &mut Rng,
) -> (Model, Option<Model>) {
    let mut acked = start.clone();
    let Ok(mut pager) = Pager::open(vfs, path, opts(r)) else {
        return (acked, None);
    };
    loop {
        let mut next = acked.clone();
        let done = (|| {
            let root = match pager.header().kv_root {
                0 => {
                    let t = BTree::create(&pager)?;
                    pager.update_header(|h| h.kv_root = t.root());
                    t.root()
                }
                root => root,
            };
            let tree = BTree::open(&pager, root);
            // Mostly small transactions, now and then one bigger than
            // the pool, so pages are stolen and logged twice.
            let n = if r.below(8) == 0 { 60 } else { 1 + r.below(12) };
            for _ in 0..n {
                let k = (r.below(400) as u32).to_be_bytes().to_vec();
                if r.below(5) == 0 {
                    tree.delete(&k)?;
                    next.remove(&k);
                } else {
                    let len = if r.below(15) == 0 { 6_000 } else { 30 };
                    let v = vec![r.below(256) as u8; len];
                    tree.put(&k, &v)?;
                    next.insert(k, v);
                }
            }
            Ok::<(), platodb_store::StoreError>(())
        })();
        if done.is_err() {
            return (acked, None); // crashed before the commit began
        }
        match pager.commit() {
            Ok(_) => acked = next,
            // The commit may or may not have reached the disk.
            Err(_) => return (acked, Some(next)),
        }
    }
}

#[test]
fn crashes_lose_nothing_that_was_committed() {
    let rounds: u64 = std::env::var("PLATODB_CRASHES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100);
    let path = Path::new("c.db");
    let mut r = Rng(6);
    let (mut acked_n, mut inflight_n, mut crashes) = (0u64, 0u64, 0u64);
    let mut counts = CrashCounts::default();
    let mut stops: HashMap<&'static str, u64> = HashMap::new();
    for _ in 0..rounds {
        // A fresh database, durable before the first crash.
        let base = MemVfs::new();
        drop(Pager::create(&base, path, Options::default()).unwrap());
        let mut vfs = FaultVfs::new(base);
        let mut state = Model::new();
        for _ in 0..3 {
            let ops = vfs.faults.lock().unwrap().ops;
            vfs.faults.lock().unwrap().crash_after = Some(ops + r.below(400));
            let (acked, inflight) = run_until_crash(&vfs, path, &state, &mut r);
            let (image, c) = vfs.crash_image(r.next());
            crashes += 1;
            counts.kept += c.kept;
            counts.lost += c.lost;
            counts.torn += c.torn;
            let pager = Pager::open(&image, path, Options::default())
                .unwrap_or_else(|e| panic!("crash {crashes}: open: {e}"));
            let stop = match pager.recovery().stop {
                Stop::NoHeader => "no header",
                Stop::BadHeader(_) => "bad header",
                Stop::End => "end of file",
                Stop::Short(_) => "frame cut short",
                Stop::Salt(_) => "old salt",
                Stop::Number(_) => "wrong frame number",
                Stop::Crc(_) => "crc chain broken",
                Stop::Page(_) => "damaged page",
                Stop::Empty(_) => "empty frame",
            };
            *stops.entry(stop).or_default() += 1;
            let got = contents(&pager)
                .unwrap_or_else(|e| panic!("crash {crashes}: {e}"));
            if got == acked {
                acked_n += 1;
            } else if inflight.as_ref() == Some(&got) {
                inflight_n += 1;
            } else {
                panic!(
                    "crash {crashes}: recovered {} keys; last commit had {}",
                    got.len(),
                    acked.len()
                );
            }
            drop(pager);
            state = got;
            vfs = FaultVfs::new(image);
        }
    }
    println!(
        "{crashes} crashes: {acked_n} recovered the last commit, \
         {inflight_n} the one in flight"
    );
    println!(
        "unsynced writes: {} kept, {} lost, {} torn",
        counts.kept, counts.lost, counts.torn
    );
    let mut s: Vec<_> = stops.into_iter().collect();
    s.sort();
    for (k, n) in s {
        println!("scan stopped at {k:<20} {n:>6}");
    }
}
