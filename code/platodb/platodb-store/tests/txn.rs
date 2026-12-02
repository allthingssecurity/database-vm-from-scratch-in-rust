//! Transactions, snapshots and locks (chapter 7, spec 12): two or more
//! connections on one file, each with its own handles, so the byte-range
//! locks of the operating system decide between them exactly as they do
//! between processes. The steps run in one thread in a fixed order, so
//! the results are the same on every run; the last two tests use threads
//! and check only what no timing can change.

use platodb_format::{Value, key, row};
use platodb_store::{Connection, Options, OsVfs, StoreError, Txn};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A fresh database in the temporary folder, removed when dropped.
struct TempDb(PathBuf);

impl TempDb {
    fn new(name: &str) -> TempDb {
        let p = std::env::temp_dir()
            .join(format!("platodb-txn-{}-{name}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(platodb_store::wal_path(&p));
        Connection::create(&OsVfs, &p, Options::default())
            .unwrap()
            .close()
            .unwrap();
        TempDb(p)
    }

    fn open(&self) -> Connection {
        self.open_with(Options::default())
    }

    fn open_with(&self, o: Options) -> Connection {
        Connection::open(&OsVfs, Path::new(&self.0), o).unwrap()
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(platodb_store::wal_path(&self.0));
    }
}

fn k(n: i64) -> Vec<u8> {
    key::encode(&[Value::Int(n)])
}

fn v(n: i64) -> Vec<u8> {
    row::encode(&[Value::Int(n)])
}

fn get(c: &mut Connection, n: i64) -> Option<i64> {
    let bytes = c.get(&k(n)).unwrap()?;
    match row::decode(&bytes).unwrap()[..] {
        [Value::Int(x)] => Some(x),
        _ => panic!("not an integer"),
    }
}

#[test]
fn a_reader_keeps_its_snapshot_while_the_writer_commits() {
    let db = TempDb::new("snapshot");
    let (mut w, mut r) = (db.open(), db.open());
    w.put(&k(1), &v(10)).unwrap();
    r.begin().unwrap();
    assert_eq!(get(&mut r, 1), Some(10)); // the snapshot is taken here
    for i in 11..=60 {
        w.put(&k(1), &v(i)).unwrap(); // 50 commits; none waits
    }
    assert_eq!(get(&mut r, 1), Some(10));
    r.commit().unwrap();
    assert_eq!(get(&mut r, 1), Some(60)); // a new snapshot
}

#[test]
fn one_writer_at_a_time() {
    let db = TempDb::new("writer");
    let (mut a, mut b) = (db.open(), db.open());
    a.begin_write().unwrap();
    a.put(&k(1), &v(1)).unwrap();
    let e = b.put(&k(2), &v(2)).unwrap_err();
    assert!(matches!(e, StoreError::Busy { .. }), "{e}");
    assert_eq!(e.sqlstate(), Some("55P03"));
    assert_eq!(get(&mut b, 1), None); // readers do not wait
    a.commit().unwrap();
    b.put(&k(2), &v(2)).unwrap();
    assert_eq!((get(&mut b, 1), get(&mut a, 2)), (Some(1), Some(2)));
}

#[test]
fn a_stale_snapshot_cannot_write() {
    let db = TempDb::new("stale");
    let (mut a, mut b) = (db.open(), db.open());
    a.put(&k(1), &v(10)).unwrap();
    a.begin().unwrap();
    let x = get(&mut a, 1).unwrap();
    b.put(&k(1), &v(20)).unwrap(); // commits after a's snapshot
    let e = a.put(&k(1), &v(x + 1)).unwrap_err();
    assert!(matches!(e, StoreError::Snapshot), "{e}");
    assert_eq!(e.sqlstate(), Some("40001"));
    a.rollback().unwrap();
    // Run again: a new snapshot sees b's commit, and the write goes in.
    a.begin().unwrap();
    let x = get(&mut a, 1).unwrap();
    a.put(&k(1), &v(x + 1)).unwrap();
    a.commit().unwrap();
    assert_eq!(get(&mut b, 1), Some(21));
}

#[test]
fn rollback_forgets_even_stolen_pages() {
    let db = TempDb::new("rollback");
    // Four frames: a big transaction steals pages to the WAL.
    let o = Options {
        frames: 4,
        ..Options::default()
    };
    let mut a = db.open_with(o);
    a.put(&k(0), &v(0)).unwrap();
    a.begin().unwrap();
    for i in 1..2000 {
        a.put(&k(i), &v(i)).unwrap();
    }
    assert!(a.pager().wal_state().1 > a.pager().wal_state().2);
    a.rollback().unwrap();
    assert_eq!(a.pager().wal_state().1, a.pager().wal_state().2);
    assert_eq!(a.scan().unwrap().len(), 1);
    // Another connection, and the next transaction, agree.
    let mut b = db.open();
    assert_eq!((get(&mut b, 0), get(&mut b, 5)), (Some(0), None));
    a.put(&k(7), &v(7)).unwrap();
    assert_eq!(b.scan().unwrap().len(), 2);
    a.close().unwrap();
    let mut c = db.open();
    assert_eq!(c.scan().unwrap().len(), 2);
}

#[test]
fn a_checkpoint_stops_at_the_oldest_reader() {
    let db = TempDb::new("checkpoint");
    let o = Options {
        checkpoint_frames: u32::MAX,
        ..Options::default()
    };
    let (mut w, mut r) = (db.open_with(o), db.open());
    for i in 0..10 {
        w.put(&k(i), &v(i)).unwrap();
    }
    r.begin().unwrap();
    assert_eq!(get(&mut r, 9), Some(9));
    let mark = r.pager().snapshot();
    for i in 0..10 {
        w.put(&k(i), &v(100 + i)).unwrap();
    }
    w.pager_mut().checkpoint().unwrap();
    let (_, frames, committed) = w.pager().wal_state();
    assert_eq!(w.pager().wal_stats().checkpoints, 1);
    assert!(frames == committed && committed > mark, "wal kept");
    // The file got the frames up to the reader's mark, no further: the
    // reader still sees its snapshot, page by page.
    assert_eq!(get(&mut r, 3), Some(3));
    let mut fresh = db.open();
    assert_eq!(get(&mut fresh, 3), Some(103));
    drop(fresh);
    r.commit().unwrap();
    w.pager_mut().checkpoint().unwrap();
    assert_eq!(w.pager().wal_state().2, 0, "no reader: wal restarted");
    assert_eq!(get(&mut r, 3), Some(103));
}

#[test]
fn begin_twice_is_an_error() {
    let db = TempDb::new("twice");
    let mut a = db.open();
    a.begin().unwrap();
    assert!(matches!(a.begin(), Err(StoreError::InTransaction)));
    assert_eq!(a.pager().txn(), Txn::None); // nothing read yet
    get(&mut a, 1);
    assert_eq!(a.pager().txn(), Txn::Read);
    a.commit().unwrap();
    assert_eq!(a.pager().txn(), Txn::None);
}

/// Four threads move money between two accounts, one unit at a time,
/// in write transactions; two threads read both accounts in read
/// transactions. Every reader sees the same total, and at the end all
/// 800 transfers are there.
#[test]
fn threads_transfer_and_readers_see_the_same_total() {
    let db = TempDb::new("threads");
    let o = Options {
        busy_timeout: Duration::from_secs(30),
        checkpoint_frames: 50,
        ..Options::default()
    };
    let mut c = db.open_with(o);
    c.put(&k(1), &v(1000)).unwrap();
    c.put(&k(2), &v(0)).unwrap();
    let path = db.0.clone();
    std::thread::scope(|s| {
        for _ in 0..4 {
            let path = path.clone();
            s.spawn(move || {
                let mut c = Connection::open(&OsVfs, &path, o).unwrap();
                for _ in 0..200 {
                    c.begin_write().unwrap();
                    let a = get(&mut c, 1).unwrap();
                    let b = get(&mut c, 2).unwrap();
                    c.put(&k(1), &v(a - 1)).unwrap();
                    c.put(&k(2), &v(b + 1)).unwrap();
                    c.commit().unwrap();
                }
                c.close().unwrap();
            });
        }
        for _ in 0..2 {
            let path = path.clone();
            s.spawn(move || {
                let mut c = Connection::open(&OsVfs, &path, o).unwrap();
                for _ in 0..200 {
                    c.begin().unwrap();
                    let a = get(&mut c, 1).unwrap();
                    let b = get(&mut c, 2).unwrap();
                    assert_eq!(a + b, 1000);
                    c.commit().unwrap();
                }
            });
        }
    });
    assert_eq!((get(&mut c, 1), get(&mut c, 2)), (Some(200), Some(800)));
}

/// Four threads add 1 to a counter 100 times each, with deferred
/// transactions: read, then write. Two may read the same value; the
/// second to write gets 40001 and runs again. No increment is lost.
#[test]
fn threads_increment_without_losing_an_update() {
    let db = TempDb::new("counter");
    let o = Options {
        busy_timeout: Duration::from_secs(30),
        ..Options::default()
    };
    db.open().put(&k(1), &v(0)).unwrap();
    let path = db.0.clone();
    let retries: usize = std::thread::scope(|s| {
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                s.spawn(move || {
                    let mut c = Connection::open(&OsVfs, &path, o).unwrap();
                    let mut retries = 0;
                    for _ in 0..100 {
                        loop {
                            c.begin().unwrap();
                            let x = get(&mut c, 1).unwrap();
                            match c.put(&k(1), &v(x + 1)) {
                                Ok(()) => break c.commit().unwrap(),
                                Err(StoreError::Snapshot) => {
                                    c.rollback().unwrap();
                                    retries += 1;
                                }
                                Err(e) => panic!("{e}"),
                            }
                        }
                    }
                    retries
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).sum()
    });
    assert_eq!(get(&mut db.open(), 1), Some(400));
    eprintln!("400 increments, {retries} retried after 40001");
}
