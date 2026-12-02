//! Chapter 8: what a sync promises, and what happens when it fails (spec
//! 12.4, 13.1.3). The fault-injecting Vfs fails one sync the way Linux
//! does: the writes it covered never reach the disk, stay readable from
//! the cache, and a second sync reports success without writing them.
//! platodb must stop at the first failure, never retry, and after it is
//! reopened, lose no commit it reports from then on.
//!
//! PLATODB_SYNC_ROUNDS sets the rounds of the random test (default 300).
use platodb_store::check::check;
use platodb_store::{
    BTree, Cursor, FaultVfs, MemVfs, Options, Pager, StoreError, SyncMode, Vfs,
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

/// One transaction of random puts and deletes on top of `model`. Returns
/// the model it would leave and the result of its commit; an error before
/// the commit returns `None` as the model.
fn transaction(
    pager: &mut Pager,
    model: &Model,
    r: &mut Rng,
) -> (Option<Model>, Result<(), StoreError>) {
    let mut next = model.clone();
    let done = (|| {
        let root = match pager.header().kv_root {
            0 => {
                let t = BTree::create(pager)?;
                pager.update_header(|h| h.kv_root = t.root());
                t.root()
            }
            root => root,
        };
        let tree = BTree::open(pager, root);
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
        Ok::<(), StoreError>(())
    })();
    if let Err(e) = done {
        return (None, Err(e));
    }
    (Some(next), pager.commit().map(|_| ()))
}

fn opts(r: &mut Rng) -> Options {
    Options {
        frames: 4 + r.below(12) as usize,
        checkpoint_frames: 10 + r.below(60) as u32,
        ..Options::default()
    }
}

fn new_db(path: &Path) -> FaultVfs<MemVfs> {
    let base = MemVfs::new();
    drop(Pager::create(&base, path, Options::default()).unwrap());
    FaultVfs::new(base)
}

#[test]
fn a_failed_sync_stops_the_pager_and_is_never_retried() {
    let path = Path::new("s.db");
    let vfs = new_db(path);
    let mut r = Rng(1);
    let mut p = Pager::open(&vfs, path, Options::default()).unwrap();
    let (m, done) = transaction(&mut p, &Model::new(), &mut r);
    done.unwrap();
    let syncs = vfs.faults.lock().unwrap().syncs;
    vfs.faults.lock().unwrap().fail_sync = Some(syncs);
    let (_, done) = transaction(&mut p, &m.unwrap(), &mut r);
    let e = done.unwrap_err();
    assert_eq!(e.sqlstate(), Some("58030"));
    assert!(e.to_string().starts_with("could not sync the WAL"), "{e}");
    // Nothing more: no read, no write, and above all no second sync.
    assert!(matches!(p.get(1), Err(StoreError::Broken)));
    assert!(matches!(p.begin_write(), Err(StoreError::Broken)));
    assert!(matches!(p.checkpoint(), Err(StoreError::Broken)));
    p.close().unwrap();
    assert_eq!(vfs.faults.lock().unwrap().syncs, syncs + 1);
}

/// The 2018 story in four lines: write, a sync that fails, a sync that
/// succeeds, and the data is not on the disk although every read says it
/// is there.
#[test]
fn a_retried_sync_says_yes_and_the_data_is_gone() {
    let vfs = FaultVfs::new(MemVfs::new());
    let f = vfs.open(Path::new("f"), true).unwrap();
    vfs.sync_dir(Path::new("f"), SyncMode::Full).unwrap();
    f.write_at(b"committed", 0).unwrap();
    vfs.faults.lock().unwrap().fail_sync = Some(0);
    assert!(f.sync(SyncMode::Full).is_err());
    assert!(f.sync(SyncMode::Full).is_ok()); // the retry
    let mut b = [0u8; 9];
    f.read_at(&mut b, 0).unwrap();
    assert_eq!(&b, b"committed"); // the cache still has it
    let (image, _) = vfs.crash_image(7);
    let after = image.open(Path::new("f"), false).unwrap();
    assert_eq!(after.size().unwrap(), 0); // the disk never did
}

/// A file created without a sync of its directory may be missing after a
/// crash, even if its own data was synced; platodb syncs the directory
/// after it creates the database and its WAL. The plain file lives in
/// another directory, which nobody syncs.
#[test]
fn a_new_file_needs_its_directory_synced() {
    let path = Path::new("d.db");
    let (mut gone, mut kept) = (0, 0);
    for seed in 0..20 {
        let vfs = FaultVfs::new(MemVfs::new());
        let plain = Path::new("other").join("plain");
        let f = vfs.open(&plain, true).unwrap();
        f.write_at(b"data", 0).unwrap();
        f.sync(SyncMode::Full).unwrap();
        let mut p = Pager::create(&vfs, path, Options::default()).unwrap();
        let mut r = Rng(seed);
        let (m, done) = transaction(&mut p, &Model::new(), &mut r);
        done.unwrap();
        drop(p);
        let (image, c) = vfs.crash_image(seed);
        // Only the file whose directory was never synced can vanish.
        gone += c.files_lost;
        kept += image.open(&plain, false).is_ok() as u64;
        let p = Pager::open(&image, path, Options::default()).unwrap();
        assert_eq!(contents(&p).unwrap(), m.unwrap(), "seed {seed}");
    }
    println!("20 crashes: the unsynced name lost {gone} times, kept {kept}");
    assert!(gone > 0 && gone + kept == 20);
}

/// Random rounds: transactions until one sync fails (in a commit, in a
/// checkpoint or in a new WAL header), then the database is reopened on
/// the same files, as the cache shows them, and more transactions commit.
/// After a crash, every commit reported after the reopening is there.
#[test]
fn after_a_failed_sync_and_a_reopen_no_reported_commit_is_lost() {
    let rounds: u64 = std::env::var("PLATODB_SYNC_ROUNDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    let path = Path::new("r.db");
    let mut r = Rng(8);
    let mut failed_in: HashMap<String, u64> = HashMap::new();
    let (mut seen, mut unseen, mut later) = (0u64, 0u64, 0u64);
    for round in 0..rounds {
        let vfs = new_db(path);
        let o = opts(&mut r);
        let mut p = Pager::open(&vfs, path, o).unwrap();
        let mut acked = Model::new();
        let syncs = vfs.faults.lock().unwrap().syncs;
        vfs.faults.lock().unwrap().fail_sync = Some(syncs + r.below(40));
        let in_doubt = loop {
            let (next, done) = transaction(&mut p, &acked, &mut r);
            match done {
                Ok(()) => acked = next.unwrap(),
                Err(StoreError::Sync(what, _)) => {
                    let at = if next.is_some() { "commit" } else { "txn" };
                    *failed_in.entry(format!("{what} ({at})")).or_default() +=
                        1;
                    break next;
                }
                Err(e) => panic!("round {round}: {e}"),
            }
        };
        assert!(matches!(p.begin_write(), Err(StoreError::Broken)));
        drop(p);
        // The application starts again, on the files as the cache shows
        // them: the commit whose sync failed may be visible or not.
        let mut p = Pager::open(&vfs, path, o).unwrap();
        let now = contents(&p).unwrap();
        if now == acked {
            unseen += 1;
        } else if Some(&now) == in_doubt.as_ref() {
            seen += 1;
        } else {
            panic!("round {round}: after reopening, neither state");
        }
        acked = now;
        for _ in 0..1 + r.below(20) {
            let (next, done) = transaction(&mut p, &acked, &mut r);
            done.unwrap_or_else(|e| panic!("round {round}: {e}"));
            acked = next.unwrap();
            later += 1;
        }
        drop(p);
        let (image, _) = vfs.crash_image(r.next());
        let p = Pager::open(&image, path, Options::default()).unwrap();
        let got = contents(&p).unwrap_or_else(|e| panic!("round {round}: {e}"));
        assert!(got == acked, "round {round}: a reported commit was lost");
    }
    let mut f: Vec<_> = failed_in.into_iter().collect();
    f.sort();
    for (k, n) in f {
        println!("sync failed in the {k:<22} {n:>5}");
    }
    println!(
        "{rounds} rounds: the failed commit visible after reopening {seen}, \
         not visible {unseen}; {later} later commits, none lost in a crash"
    );
}
