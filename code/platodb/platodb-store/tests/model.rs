//! The B+tree against a model: std's `BTreeMap` gets the same random
//! operations, and after every one the two must agree. Every so often the
//! whole file is checked (spec 4.4 to 4.6) and scanned both ways. The
//! seed is fixed, so a failure replays exactly; PLATODB_OPS sets the
//! number of operations (run.sh runs millions in a release build).
use platodb_store::check::check;
use platodb_store::{
    BTree, Cursor, MemVfs, Options, Pager, Policy, Seek, StoreError,
};
use std::collections::BTreeMap;
use std::ops::Bound;
use std::path::Path;

struct Rng(u64);

impl Rng {
    /// SplitMix64, as in chapters 3 and 4.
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

/// Keys from a small alphabet, so that puts overwrite and deletes hit,
/// with the bytes that matter at page boundaries (00, 01, ff); now and
/// then a long key, up to the 512-byte limit.
fn key(r: &mut Rng, space: u64) -> Vec<u8> {
    let n = r.below(space);
    let hex = format!("{n:x}").into_bytes();
    match r.below(20) {
        0 => [&hex[..], &[0x00]].concat(),
        1 => [&hex[..], &[0xff, 0x01]].concat(),
        // Long keys with a long shared prefix make long separators.
        2 => {
            let mut k = vec![b'~'; 100 + (n % 5) as usize * 100];
            k.extend_from_slice(&hex);
            k
        }
        _ => hex,
    }
}

/// Mostly small values; some of a few hundred bytes; a few that need
/// overflow pages, up to 50 KB.
fn value(r: &mut Rng) -> Vec<u8> {
    let len = match r.below(100) {
        0..=79 => r.below(40),
        80..=95 => r.below(1000),
        96..=98 => 1000 + r.below(12_000),
        _ => 40_000 + r.below(10_000),
    } as usize;
    let b = r.next() as u8;
    (0..len).map(|i| b.wrapping_add(i as u8)).collect()
}

fn ops() -> u64 {
    std::env::var("PLATODB_OPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000)
}

fn opts(frames: usize) -> Options {
    Options {
        frames,
        policy: Policy::TwoQ,
        ..Options::default()
    }
}

/// Checks the file and compares a full scan, forward and backward.
fn agree(pager: &Pager, tree: &BTree, model: &BTreeMap<Vec<u8>, Vec<u8>>) {
    let report = check(pager, &[tree.root()]);
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert_eq!(report.keys(), model.len() as u64);
    let pages: u64 = report.levels.iter().map(|l| l.pages).sum();
    println!(
        "{:>7} keys, height {}, {:>5} tree pages, {:>5} overflow, \
         {:>5} free",
        model.len(),
        report.levels.len(),
        pages,
        report.overflow_pages,
        report.free_pages
    );
    let mut c = Cursor::scan(tree);
    c.first().unwrap();
    for (k, v) in model {
        assert!(c.valid());
        assert_eq!(c.key(), &k[..]);
        assert_eq!(&c.value().unwrap(), v);
        c.next().unwrap();
    }
    assert!(!c.valid());
    c.last().unwrap();
    for (k, _) in model.iter().rev() {
        assert_eq!(c.key(), &k[..]);
        c.prev().unwrap();
    }
    assert!(!c.valid());
}

#[test]
fn random_operations_match_a_btreemap() {
    let vfs = MemVfs::new();
    let path = Path::new("model.db");
    let total = ops();
    let mut r = Rng(5);
    let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut pager = Pager::create(&vfs, path, opts(16)).unwrap();
    let root = BTree::create(&pager).unwrap().root();
    let mut done = 0;
    let mut round = 0;
    // Phases: the key space and the share of deletes change, so the tree
    // grows to several levels, shrinks back to one, and grows again.
    let phases = [(4_000, 20), (60_000, 30), (60_000, 70), (2_000, 90)];
    while done < total {
        for &(space, deletes) in &phases {
            let tree = BTree::open(&pager, root);
            let n = (total / 8).max(1);
            for _ in 0..n {
                let k = key(&mut r, space);
                let roll = r.below(100);
                if roll < deletes {
                    let had = tree.delete(&k).unwrap();
                    assert_eq!(had, model.remove(&k).is_some(), "{k:?}");
                } else if roll < 95 {
                    let v = value(&mut r);
                    let had = tree.put(&k, &v).unwrap();
                    assert_eq!(had, model.insert(k, v).is_some());
                } else {
                    seek_both_ways(&tree, &model, &k);
                }
            }
            agree(&pager, &tree, &model);
            done += n;
        }
        // Then delete most keys (every second round all of them) in a
        // random order: pages empty out, the root shrinks, and the next
        // round grows the tree again from the free list.
        let tree = BTree::open(&pager, root);
        let mut keys: Vec<Vec<u8>> = model.keys().cloned().collect();
        for i in (1..keys.len()).rev() {
            keys.swap(i, r.below(i as u64 + 1) as usize);
        }
        let keep = if round % 2 == 0 { 0 } else { keys.len() / 10 };
        for k in &keys[keep..] {
            assert!(tree.delete(k).unwrap());
            model.remove(k);
        }
        agree(&pager, &tree, &model);
        round += 1;
        // Everything must survive a commit and a reopen, with the WAL
        // read at open (no close, so no checkpoint).
        pager.commit().unwrap();
        drop(pager);
        pager = Pager::open(&vfs, path, opts(16)).unwrap();
        agree(&pager, &BTree::open(&pager, root), &model);
    }
}

/// seek_ge / seek_le and a few steps each way, against BTreeMap::range.
fn seek_both_ways(tree: &BTree, model: &BTreeMap<Vec<u8>, Vec<u8>>, k: &[u8]) {
    let mut c = Cursor::new(tree);
    c.seek(k, Seek::Ge).unwrap();
    let mut want =
        model.range::<[u8], _>((Bound::Included(k), Bound::Unbounded));
    for _ in 0..5 {
        match want.next() {
            Some((wk, _)) => assert_eq!(c.key(), &wk[..]),
            None => assert!(!c.valid()),
        }
        if !c.valid() {
            break;
        }
        c.next().unwrap();
    }
    c.seek(k, Seek::Le).unwrap();
    let mut want = model
        .range::<[u8], _>((Bound::Unbounded, Bound::Included(k)))
        .rev();
    for _ in 0..5 {
        match want.next() {
            Some((wk, _)) => assert_eq!(c.key(), &wk[..]),
            None => assert!(!c.valid()),
        }
        if !c.valid() {
            break;
        }
        c.prev().unwrap();
    }
}

#[test]
fn a_cursor_survives_deletes_under_it() {
    let vfs = MemVfs::new();
    let pager = Pager::create(&vfs, Path::new("c.db"), opts(8)).unwrap();
    let tree = BTree::create(&pager).unwrap();
    for i in 0..5_000u32 {
        tree.put(&i.to_be_bytes(), &[7; 30]).unwrap();
    }
    // Walk the keys and delete every other one as we pass it; the cursor
    // finds its place again after each change.
    let mut c = Cursor::new(&tree);
    c.first().unwrap();
    let mut seen = 0u32;
    while c.valid() {
        let k = u32::from_be_bytes(c.key().try_into().unwrap());
        assert_eq!(k, seen);
        if k % 2 == 0 {
            tree.delete(&k.to_be_bytes()).unwrap();
        }
        seen += 1;
        c.next().unwrap();
    }
    assert_eq!(seen, 5_000);
    let r = check(&pager, &[tree.root()]);
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert_eq!(r.keys(), 2_500);
}

#[test]
fn limits_are_errors() {
    let vfs = MemVfs::new();
    let pager = Pager::create(&vfs, Path::new("l.db"), opts(8)).unwrap();
    let tree = BTree::create(&pager).unwrap();
    assert!(matches!(
        tree.put(&[1; 513], b"v"),
        Err(StoreError::KeyTooLong { len: 513 })
    ));
    tree.put(&[1; 512], b"v").unwrap();
    assert_eq!(tree.get(&[1; 512]).unwrap().unwrap(), b"v");
}
