//! The pager and the buffer pool through their public API, on the
//! in-memory Vfs, a real file and a Vfs that breaks on purpose.
use platodb_format::page::PageType;
use platodb_store::{
    FaultVfs, MemVfs, Options, OsVfs, Pager, Policy, StoreError, Vfs,
};
use std::path::{Path, PathBuf};

fn opts(frames: usize) -> Options {
    Options {
        frames,
        policy: Policy::Lru,
        ..Options::default()
    }
}

/// Makes `n` pages whose byte 100 holds the page number's low byte.
fn grow(vfs: &dyn Vfs, path: &Path, n: u32) {
    let mut p = Pager::create(vfs, path, opts(4)).unwrap();
    for _ in 0..n {
        let mut page = p.allocate(PageType::Leaf).unwrap();
        let no = page.pgno();
        page[100] = no as u8;
    }
    p.commit().unwrap();
    p.close().unwrap();
}

#[test]
fn pages_survive_close_and_reopen() {
    let vfs = MemVfs::new();
    let path = Path::new("t.db");
    grow(&vfs, path, 20);
    let p = Pager::open(&vfs, path, opts(4)).unwrap();
    assert_eq!(p.page_count(), 21);
    for no in 1..21 {
        assert_eq!(p.get(no).unwrap()[100], no as u8);
    }
    let s = p.stats();
    assert_eq!((s.misses, s.reads, s.evictions), (20, 20, 16));
}

#[test]
fn a_real_file() {
    let path: PathBuf = std::env::temp_dir()
        .join(format!("platodb-pool-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(platodb_store::wal_path(&path));
    grow(&OsVfs, &path, 50);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 51 * 4096);
    let p = Pager::open(&OsVfs, &path, opts(8)).unwrap();
    assert_eq!(p.get(49).unwrap()[100], 49);
    drop(p);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(platodb_store::wal_path(&path)).unwrap();
}

#[test]
fn pinned_pages_cannot_be_evicted() {
    let vfs = MemVfs::new();
    let path = Path::new("t.db");
    grow(&vfs, path, 3);
    let p = Pager::open(&vfs, path, opts(2)).unwrap();
    let a = p.get(1).unwrap();
    let b = p.get(2).unwrap();
    assert!(matches!(p.get(3), Err(StoreError::PoolFull { frames: 2 })));
    drop(a);
    assert_eq!(p.get(3).unwrap()[100], 3);
    assert_eq!(b[100], 2);
}

#[test]
fn a_dirty_page_is_stolen_to_the_wal_not_the_file() {
    let vfs = MemVfs::new();
    let path = Path::new("t.db");
    grow(&vfs, path, 2);
    let p = Pager::open(&vfs, path, opts(1)).unwrap();
    p.get_mut(1).unwrap()[200] = 0xab;
    drop(p.get(2).unwrap()); // needs the only frame: evicts page 1
    assert_eq!(p.stats().dirty_evictions, 1);
    assert_eq!(p.wal_state().1, 1); // one frame, not committed
    assert_eq!(p.get(1).unwrap()[200], 0xab); // read back from the WAL
    // The database file still has the old page (the write-back rule).
    let db = vfs.open(path, false).unwrap();
    let mut old = vec![0u8; 4096];
    db.read_at(&mut old, 4096).unwrap();
    assert_eq!(old[200], 0);
    // Dropped without a commit: reopened, the change is gone.
    drop(p);
    let p = Pager::open(&vfs, path, opts(1)).unwrap();
    assert_eq!(p.recovery().valid, 1);
    assert_eq!(p.recovery().committed, 0);
    assert_eq!(p.get(1).unwrap()[200], 0);
}

#[test]
fn a_damaged_read_names_the_page() {
    let vfs = FaultVfs::new(MemVfs::new());
    let path = Path::new("t.db");
    grow(&vfs, path, 3);
    vfs.faults.lock().unwrap().flip_on_read = Some(2 * 4096 + 300);
    let p = Pager::open(&vfs, path, opts(4)).unwrap();
    assert!(p.get(1).is_ok());
    let err = p.get(2).err().unwrap().to_string();
    assert!(err.starts_with("page 2: checksum mismatch"), "{err}");
    assert!(p.get(3).is_ok());
}

#[test]
fn a_failed_write_is_an_error() {
    let vfs = FaultVfs::new(MemVfs::new());
    let path = Path::new("t.db");
    grow(&vfs, path, 3);
    let mut p = Pager::open(&vfs, path, opts(4)).unwrap();
    p.get_mut(1).unwrap()[200] = 1;
    vfs.faults.lock().unwrap().fail_writes_after = Some(0);
    let err = p.commit().err().unwrap().to_string();
    assert_eq!(err, "injected write failure");
    // After a failed write the pager stops (chapter 8: fsyncgate).
    vfs.faults.lock().unwrap().fail_writes_after = None;
    assert!(matches!(p.get_mut(1), Err(StoreError::Broken)));
}

#[test]
fn page_numbers_are_checked() {
    let vfs = MemVfs::new();
    let path = Path::new("t.db");
    grow(&vfs, path, 2);
    let p = Pager::open(&vfs, path, opts(2)).unwrap();
    for bad in [0, 3, u32::MAX] {
        assert!(matches!(p.get(bad), Err(StoreError::NoSuchPage { .. })));
    }
}
