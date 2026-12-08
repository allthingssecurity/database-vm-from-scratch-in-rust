//! The pager: a database file seen as numbered pages. It owns the file
//! (through a `Vfs`), the header on page 0 and the buffer pool, and it is
//! the only code that reads or writes the database file.
//!
//! Chapter 7: every page is read inside a transaction. A read
//! transaction sees a snapshot, the WAL up to a mark; a write
//! transaction holds the one writer lock. Both begin by themselves at the
//! first read or write, and end with `commit` or `rollback` (spec 12.1).
//!
//! Chapter 8: syncs follow the database's sync mode (spec 12.4); a new
//! file's directory is synced; a failed sync stops the pager for good;
//! and the first write after opening makes what recovery found durable
//! again before anything is built on it (spec 13.1.3).

use crate::evict::Policy;
use crate::group;
use crate::lock::{self, GATE, WRITER, mark_byte};
use crate::pool::{BufferPool, PageBuf, PageIo, PageMut, PageRef, Stats};
use crate::vfs::{Lock, SyncMode, Vfs, VfsFile};
use crate::wal::{Recovery, Wal, WalStats, sync};
use crate::{StoreError, page_offset};
use platodb_format::header::{Access, Header};
use platodb_format::page::{PAGE_HEADER_LEN, PageHeader, PageType};
use platodb_format::wal::WalHeader;
use platodb_format::{FormatError, PAGE_SIZE};
use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How to open a database.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Frames in the buffer pool, each one page of 4096 bytes.
    pub frames: usize,
    pub policy: Policy,
    /// Print what the pager does on stderr (PLATODB_TRACE=pager).
    pub trace: bool,
    /// Print what the WAL does on stderr (PLATODB_TRACE=wal).
    pub trace_wal: bool,
    /// Print transactions and locks on stderr (PLATODB_TRACE=txn).
    pub trace_txn: bool,
    /// Checkpoint after a commit that leaves at least this many frames
    /// in the WAL; SQLite's default is 1,000 pages too.
    pub checkpoint_frames: u32,
    /// How long to wait for the writer lock before giving up with
    /// `StoreError::Busy` (spec 12.5). Zero, SQLite's default, means one
    /// try.
    pub busy_timeout: Duration,
    /// What a sync asks of the platform (spec 12.4).
    pub sync: SyncMode,
    /// Chapter 22: group commit with the other connections of this
    /// process that open the same path with it (`group`).
    pub group_commit: bool,
}

impl Options {
    /// A pool of at most `bytes` of page memory.
    pub fn with_budget(bytes: usize) -> Options {
        Options {
            frames: (bytes / PAGE_SIZE).max(1),
            ..Options::default()
        }
    }
}

impl Default for Options {
    /// 2 MiB of pages, like SQLite's default cache of 2,000 KiB.
    fn default() -> Options {
        Options {
            frames: 512,
            policy: Policy::TwoQ,
            trace: false,
            trace_wal: false,
            trace_txn: false,
            checkpoint_frames: 1000,
            busy_timeout: Duration::ZERO,
            sync: SyncMode::Full,
            group_commit: false,
        }
    }
}

/// Where a connection stands (spec 12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Txn {
    None,
    /// A snapshot: the first `mark` frames of the WAL, then the file.
    Read,
    /// The writer lock is held; reads see the transaction's own frames.
    Write,
}

/// The gate is held for a short scan only, so a connection waits for it
/// at least this long whatever its busy timeout says.
const GATE_WAIT: Duration = Duration::from_secs(2);

pub struct Pager {
    db: Box<dyn VfsFile>,
    wal: RefCell<Wal>,
    recovery: Recovery,
    header: RefCell<Header>,
    header_dirty: Cell<bool>,
    pool: BufferPool,
    access: Access,
    /// Raised by every change to a page; a cursor that sees it move
    /// finds its place again by key (chapter 5).
    generation: Cell<u64>,
    checkpoint_frames: u32,
    /// This pager committed something: closing it checkpoints.
    wrote: Cell<bool>,
    /// Chapter 22: the path that names the file for group commit, when
    /// the options ask for it.
    group: Option<String>,
    /// A write or a sync failed. What reached the disk is unknown, so
    /// the pager refuses all further work; reopening recovers from the
    /// WAL (chapter 8 tells the fsync story behind this rule).
    broken: Cell<bool>,
    txn: Cell<Txn>,
    /// The snapshot: frames of the WAL a read transaction sees.
    mark: Cell<u32>,
    /// The read-mark byte this connection holds (spec 4.7).
    held_mark: Cell<Option<u32>>,
    /// The WAL moved on while a transaction was open: the pool's pages
    /// must go before the next transaction.
    stale: Cell<bool>,
    busy_timeout: Duration,
    trace_txn: bool,
    sync: SyncMode,
    /// Opened, and nothing written yet: the first write transaction
    /// makes the recovered state durable again first (`renew`).
    renew: Cell<bool>,
    /// Chapter 22: a transaction block (BEGIN ... COMMIT over several
    /// statements) is open, so `commit` keeps the transaction going.
    hold: Cell<bool>,
}

/// Page numbers a free-list trunk page holds (spec 4.6).
pub const TRUNK_CAPACITY: usize = (PAGE_SIZE - PAGE_HEADER_LEN) / 4;

/// The WAL beside a database file: its name with "-wal" added, as SQLite
/// names it.
pub fn wal_path(db: &Path) -> PathBuf {
    let mut s = db.as_os_str().to_owned();
    s.push("-wal");
    PathBuf::from(s)
}

/// Opens the WAL if it exists; a writable database gets a new, empty one,
/// and its directory is synced so that the new name survives a power cut
/// with the frames that will be synced into it (spec 13.1.3).
fn open_wal(
    vfs: &dyn Vfs,
    db: &Path,
    create: bool,
    mode: SyncMode,
) -> Result<Option<Box<dyn VfsFile>>, StoreError> {
    let path = wal_path(db);
    match vfs.open(&path, false) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
            let f = vfs.open(&path, true)?;
            vfs.sync_dir(&path, mode)
                .map_err(|e| StoreError::Sync("directory", e))?;
            Ok(Some(f))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The header as a snapshot of `mark` frames sees it: page 0's newest
/// frame before the mark, else the database file's page 0.
fn read_header(
    db: &dyn VfsFile,
    wal: &Wal,
    mark: u32,
) -> Result<Header, StoreError> {
    let mut p = vec![0u8; PAGE_SIZE];
    match wal.find(0, mark) {
        Some(f) => wal.read(f, &mut p)?,
        None => {
            let n = PAGE_SIZE.min(db.size()? as usize);
            db.read_at(&mut p[..n], 0)?;
            return Ok(Header::decode(&p[..n])?.0);
        }
    }
    Ok(Header::decode(&p)?.0)
}

impl Pager {
    /// Creates a new database file: page 0 and nothing else, and an
    /// empty WAL beside it.
    pub fn create(
        vfs: &dyn Vfs,
        path: &Path,
        opts: Options,
    ) -> Result<Pager, StoreError> {
        let file = vfs.open(path, true)?;
        let header = Header::new();
        file.write_at(&header.encode(), 0)?;
        sync(&*file, opts.sync, "database file")?;
        // open_wal syncs the directory, for both new names.
        let wal = open_wal(vfs, path, true, opts.sync)?;
        if let Some(w) = &wal {
            w.set_size(0)?;
        }
        let p = Pager::with(file, wal, header, Access::ReadWrite, opts)?;
        p.renew.set(false); // nothing recovered, nothing to renew
        Ok(p)
    }

    /// Opens an existing file: scans its WAL and rebuilds the index
    /// (recovery, spec 4.10), then reads the newest committed header.
    pub fn open(
        vfs: &dyn Vfs,
        path: &Path,
        opts: Options,
    ) -> Result<Pager, StoreError> {
        let file = vfs.open(path, false)?;
        let size = file.size()?;
        let mut page0 = vec![0u8; PAGE_SIZE.min(size as usize)];
        file.read_at(&mut page0, 0)?;
        let (header, access) = Header::decode(&page0)?;
        let wal = open_wal(vfs, path, access == Access::ReadWrite, opts.sync)?;
        let mut p = Pager::with(file, wal, header, access, opts)?;
        if opts.group_commit {
            p.group = Some(path.to_string_lossy().into_owned());
            p.wal.borrow_mut().set_deferred(true);
        }
        Ok(p)
    }

    fn with(
        db: Box<dyn VfsFile>,
        wal: Option<Box<dyn VfsFile>>,
        file_header: Header,
        access: Access,
        o: Options,
    ) -> Result<Pager, StoreError> {
        let seed = file_header.change_counter as u64;
        // Recovery is a scan, done under the gate like a reader's (spec
        // 4.7): no checkpoint may restart the WAL in the middle of it.
        let wait = o.busy_timeout.max(GATE_WAIT);
        lock::take(&*db, GATE, Lock::Shared, wait, "the gate")?;
        let opened =
            Wal::open(wal, seed, o.trace_wal, o.sync).and_then(|(w, r)| {
                let h = read_header(&*db, &w, w.committed())?;
                Ok((w, r, h))
            });
        db.unlock(GATE, 1)?;
        let (wal, recovery, header) = opened?;
        let db_size = db.size()?;
        if wal.committed() == 0 && db_size < page_offset(header.page_count) {
            return Err(StoreError::Format(FormatError::Truncated {
                what: "database file",
                offset: db_size as usize,
            }));
        }
        if wal.committed() > 0 && wal.db_pages() != header.page_count {
            return Err(StoreError::Corrupt {
                page: 0,
                what: format!(
                    "last commit says {} pages, header says {}",
                    wal.db_pages(),
                    header.page_count
                ),
            });
        }
        Ok(Pager {
            db,
            wal: RefCell::new(wal),
            recovery,
            header: RefCell::new(header),
            header_dirty: Cell::new(false),
            pool: BufferPool::new(o.frames, o.policy, o.trace),
            access,
            generation: Cell::new(0),
            checkpoint_frames: o.checkpoint_frames,
            wrote: Cell::new(false),
            group: None,
            broken: Cell::new(false),
            txn: Cell::new(Txn::None),
            mark: Cell::new(0),
            held_mark: Cell::new(None),
            stale: Cell::new(false),
            busy_timeout: o.busy_timeout,
            trace_txn: o.trace_txn,
            sync: o.sync,
            renew: Cell::new(true),
            hold: Cell::new(false),
        })
    }

    /// What a sync asks of the platform for this database (spec 12.4).
    pub fn sync_mode(&self) -> SyncMode {
        self.sync
    }

    /// What the scan of the WAL found when the database was opened.
    pub fn recovery(&self) -> &Recovery {
        &self.recovery
    }

    pub fn wal_stats(&self) -> WalStats {
        self.wal.borrow().stats()
    }

    /// The WAL's header, its frames, and how many are committed.
    pub fn wal_state(&self) -> (WalHeader, u32, u32) {
        let w = self.wal.borrow();
        (w.header(), w.frames(), w.committed())
    }

    pub fn header(&self) -> Header {
        self.header.borrow().clone()
    }

    /// The database file's size; until a checkpoint, pages may exist
    /// only in the WAL.
    pub fn file_size(&self) -> Result<u64, StoreError> {
        Ok(self.db.size()?)
    }

    pub fn page_count(&self) -> u32 {
        self.header.borrow().page_count
    }

    pub fn pool(&self) -> &BufferPool {
        &self.pool
    }

    pub fn stats(&self) -> Stats {
        self.pool.stats()
    }

    fn check(&self, pgno: u32) -> Result<(), StoreError> {
        let count = self.page_count();
        if pgno == 0 || pgno >= count {
            return Err(StoreError::NoSuchPage { page: pgno, count });
        }
        Ok(())
    }

    /// Page `pgno`, pinned, for reading.
    pub fn get(&self, pgno: u32) -> Result<PageRef<'_>, StoreError> {
        self.read_txn()?;
        self.check(pgno)?;
        self.pool.get(self, pgno, false)
    }

    /// Page `pgno` for a scan that reads it once: if it has to be read
    /// from the file, it is the first page to leave the pool again, and
    /// if it is already cached, the scan does not count as a use.
    pub fn get_once(&self, pgno: u32) -> Result<PageRef<'_>, StoreError> {
        self.read_txn()?;
        self.check(pgno)?;
        self.pool.get(self, pgno, true)
    }

    /// Page `pgno`, pinned, for changing.
    pub fn get_mut(&self, pgno: u32) -> Result<PageMut<'_>, StoreError> {
        self.writable()?;
        self.check(pgno)?;
        self.generation.set(self.generation.get() + 1);
        self.pool.get_mut(self, pgno, true)
    }

    /// Every change to a page goes through here: it opens the write
    /// transaction if none is open yet.
    fn writable(&self) -> Result<(), StoreError> {
        self.usable()?;
        if self.access == Access::ReadOnly {
            return Err(StoreError::ReadOnly);
        }
        self.write_txn()
    }

    /// Counts changes to pages. Code that remembers a position inside a
    /// page (a cursor) compares it to know whether the page may have
    /// changed under it.
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    /// Changes the header; it is logged by the next commit.
    pub fn update_header(&self, f: impl FnOnce(&mut Header)) {
        f(&mut self.header.borrow_mut());
        self.header_dirty.set(true);
    }

    /// A page for new content, with an empty page header of type `ty`:
    /// one from the free list if there is any (spec 4.6), else a new page
    /// at the end of the file. Its old bytes are never read.
    pub fn allocate(&self, ty: PageType) -> Result<PageMut<'_>, StoreError> {
        self.writable()?;
        let pgno = match self.pop_free()? {
            Some(pgno) => pgno,
            None => {
                let mut h = self.header.borrow_mut();
                h.page_count += 1;
                h.page_count - 1
            }
        };
        self.header_dirty.set(true);
        let mut page = self.fresh(pgno)?;
        let empty = PageHeader {
            ty,
            cells: 0,
            content: PAGE_SIZE as u16,
            holes: 0,
            link: 0,
        };
        empty.write(&mut page[..]);
        Ok(page)
    }

    /// Page `pgno` for overwriting: not read from the file, all zeros.
    fn fresh(&self, pgno: u32) -> Result<PageMut<'_>, StoreError> {
        self.generation.set(self.generation.get() + 1);
        let mut page = self.pool.get_mut(self, pgno, false)?;
        page.fill(0); // it may still be cached with its old bytes
        Ok(page)
    }

    /// Gives page `pgno` back: it goes on the free list (spec 4.6). The
    /// head trunk page takes its number if it has room; otherwise the
    /// page itself becomes the new head trunk. The file never shrinks.
    pub fn free(&self, pgno: u32) -> Result<(), StoreError> {
        self.writable()?;
        self.check(pgno)?;
        let head = self.header.borrow().freelist_head;
        if head != 0 {
            let mut trunk = self.trunk(head)?;
            let n = trunk.cells as usize;
            if n < TRUNK_CAPACITY {
                let mut page = self.get_mut(head)?;
                let at = PAGE_HEADER_LEN + 4 * n;
                page[at..at + 4].copy_from_slice(&pgno.to_le_bytes());
                trunk.cells += 1;
                trunk.write(&mut page[..]);
                self.update_header(|h| h.freelist_count += 1);
                return Ok(());
            }
        }
        let mut page = self.fresh(pgno)?;
        let trunk = PageHeader {
            ty: PageType::FreeTrunk,
            cells: 0,
            content: PAGE_SIZE as u16,
            holes: 0,
            link: head,
        };
        trunk.write(&mut page[..]);
        self.update_header(|h| {
            h.freelist_head = pgno;
            h.freelist_count += 1;
        });
        Ok(())
    }

    /// The header of free-list trunk page `pgno`, checked.
    fn trunk(&self, pgno: u32) -> Result<PageHeader, StoreError> {
        let page = self.get(pgno)?;
        let h = PageHeader::read(&page[..], pgno)?;
        if h.ty != PageType::FreeTrunk {
            return Err(StoreError::Corrupt {
                page: pgno,
                what: format!("{} page on the free list", h.ty.name()),
            });
        }
        if h.cells as usize > TRUNK_CAPACITY {
            return Err(StoreError::Corrupt {
                page: pgno,
                what: format!("free-list trunk with {} entries", h.cells),
            });
        }
        Ok(h)
    }

    /// Takes a page off the free list: the last number on the head trunk,
    /// or, when the trunk holds none, the trunk page itself.
    fn pop_free(&self) -> Result<Option<u32>, StoreError> {
        let head = self.header.borrow().freelist_head;
        if head == 0 {
            return Ok(None);
        }
        let mut trunk = self.trunk(head)?;
        if trunk.cells == 0 {
            self.update_header(|h| {
                h.freelist_head = trunk.link;
                h.freelist_count = h.freelist_count.saturating_sub(1);
            });
            return Ok(Some(head));
        }
        let mut page = self.get_mut(head)?;
        let at = PAGE_HEADER_LEN + 4 * (trunk.cells as usize - 1);
        let pgno = u32::from_le_bytes(page[at..at + 4].try_into().unwrap());
        page[at..at + 4].fill(0);
        trunk.cells -= 1;
        trunk.write(&mut page[..]);
        drop(page);
        self.update_header(|h| {
            h.freelist_count = h.freelist_count.saturating_sub(1);
        });
        self.check(pgno).map_err(|_| StoreError::Corrupt {
            page: head,
            what: format!("free page {pgno} is not in the file"),
        })?;
        Ok(Some(pgno))
    }

    fn usable(&self) -> Result<(), StoreError> {
        if self.broken.get() {
            return Err(StoreError::Broken);
        }
        Ok(())
    }

    /// Where this connection stands: no transaction, reading, writing.
    pub fn txn(&self) -> Txn {
        self.txn.get()
    }

    /// The snapshot of the open read transaction: how many WAL frames
    /// it sees (spec 12.2).
    pub fn snapshot(&self) -> u32 {
        self.mark.get()
    }

    fn trace(&self, what: impl FnOnce() -> String) {
        if self.trace_txn {
            eprintln!("txn: {}", what());
        }
    }

    /// Opens a read transaction unless one is open (spec 12.2): under
    /// the gate, bring the WAL index up to date, take the last commit
    /// frame as the snapshot's mark, and hold that mark's byte shared
    /// until the transaction ends, so no checkpoint copies past it.
    pub fn begin(&self) -> Result<(), StoreError> {
        self.read_txn()
    }

    fn read_txn(&self) -> Result<(), StoreError> {
        if self.txn.get() != Txn::None {
            return Ok(());
        }
        self.usable()?;
        let wait = self.busy_timeout.max(GATE_WAIT);
        lock::take(&*self.db, GATE, Lock::Shared, wait, "the gate")?;
        let done = self.refresh().and_then(|()| {
            let m = self.wal.borrow().committed();
            // Never conflicts: exclusive locks on marks are only taken
            // with the gate held exclusively, and we hold it shared.
            lock::take(&*self.db, mark_byte(m), Lock::Shared, wait, "a mark")?;
            self.mark.set(m);
            self.held_mark.set(Some(m));
            Ok(m)
        });
        self.db.unlock(GATE, 1)?;
        let m = done?;
        self.txn.set(Txn::Read);
        self.trace(|| format!("begin read, snapshot of {m} wal frames"));
        Ok(())
    }

    /// Opens the write transaction (spec 12.1): takes the writer lock,
    /// waiting at most the busy timeout. A read transaction becomes a
    /// write transaction only if its snapshot is still the newest
    /// commit; otherwise its reads may be stale and its writes would be
    /// based on them, so it fails with `StoreError::Snapshot` and must
    /// roll back (spec 12.3).
    pub fn begin_write(&self) -> Result<(), StoreError> {
        self.writable()
    }

    fn write_txn(&self) -> Result<(), StoreError> {
        let state = self.txn.get();
        if state == Txn::Write {
            return Ok(());
        }
        let wait = self.busy_timeout;
        lock::take(
            &*self.db,
            WRITER,
            Lock::Exclusive,
            wait,
            "the writer lock",
        )?;
        let done = self.catch_up(state == Txn::None);
        if let Err(e) = done {
            self.unlock_writer()?;
            self.trace(|| format!("begin write failed: {e}"));
            return Err(e);
        }
        if state == Txn::Read
            && self.wal.borrow().committed() != self.mark.get()
        {
            self.unlock_writer()?;
            self.trace(|| {
                let now = self.wal.borrow().committed();
                format!(
                    "upgrade refused: snapshot of {} frames, newest {now}",
                    self.mark.get()
                )
            });
            return Err(StoreError::Snapshot);
        }
        if self.renew.replace(false)
            && let Err(e) = self.renew_durable()
        {
            self.broken.set(true);
            self.unlock_writer()?;
            return Err(e);
        }
        self.mark.set(self.wal.borrow().committed());
        self.txn.set(Txn::Write);
        self.trace(|| format!("begin write at {} wal frames", self.mark.get()));
        Ok(())
    }

    /// The first write after opening a database, before anything is built
    /// on what recovery found (spec 13.1.3). A sync that failed in an
    /// earlier life of this file may have left frames that every reader
    /// sees in the operating system's cache but that never reached the
    /// disk, and no later sync will write them (fsyncgate). So the
    /// committed frames are copied into the database file again and it is
    /// synced, and the WAL starts over with a new header that is synced:
    /// whatever the cache held is now durable or no longer needed.
    fn renew_durable(&self) -> Result<(), StoreError> {
        // Our own read mark (a read that becomes a write) must not hold
        // back our own checkpoint (on Windows our own lock conflicts).
        if let Some(m) = self.held_mark.take() {
            self.db.unlock(mark_byte(m), 1)?;
        }
        self.trace(|| "renew: checkpoint and a new wal header".to_string());
        self.checkpoint_locked(false, true).map(|_| ())
    }

    /// With the writer lock held, nobody else can commit: read the WAL
    /// up to its end, under the gate. Only `fresh`, when no transaction
    /// was open, may forget cached pages; an open read transaction may
    /// have pages pinned, and its mark keeps its view intact anyway.
    fn catch_up(&self, fresh: bool) -> Result<(), StoreError> {
        let wait = self.busy_timeout.max(GATE_WAIT);
        lock::take(&*self.db, GATE, Lock::Shared, wait, "the gate")?;
        let done = if fresh {
            self.refresh()
        } else {
            match self.wal.borrow_mut().refresh() {
                Ok(changed) => {
                    self.stale.set(self.stale.get() || changed);
                    Ok(())
                }
                Err(e) => Err(e),
            }
        };
        self.db.unlock(GATE, 1)?;
        done
    }

    /// Brings the WAL index up to date; if another connection committed
    /// since we last looked, our cached pages and header may be old.
    fn refresh(&self) -> Result<(), StoreError> {
        let changed = self.wal.borrow_mut().refresh()?;
        if changed || self.stale.get() {
            self.pool.clear();
            self.stale.set(false);
            self.generation.set(self.generation.get() + 1);
            let w = self.wal.borrow();
            let h = read_header(&*self.db, &w, w.committed())?;
            *self.header.borrow_mut() = h;
            self.header_dirty.set(false);
        }
        Ok(())
    }

    /// Releases the writer lock, and wakes this process's connections
    /// that wait for it (chapter 22).
    fn unlock_writer(&self) -> Result<(), StoreError> {
        self.db.unlock(WRITER, 1)?;
        lock::released();
        Ok(())
    }

    /// Ends the transaction's hold on its locks.
    fn end(&self) -> Result<(), StoreError> {
        if let Some(m) = self.held_mark.take() {
            self.db.unlock(mark_byte(m), 1)?;
        }
        if self.txn.get() == Txn::Write {
            self.unlock_writer()?;
        }
        if self.txn.get() != Txn::None {
            self.trace(|| "end".to_string());
        }
        self.txn.set(Txn::None);
        Ok(())
    }

    /// Chapter 22: while `on`, `commit` leaves the open transaction open:
    /// each statement of a transaction block ends with a commit, as it
    /// would on its own, and the block's COMMIT is `release`. Rollback
    /// is never held: a statement that fails ends the whole block.
    pub fn hold(&self, on: bool) {
        self.hold.set(on);
    }

    /// Whether commits are held (a transaction block is open).
    pub fn held(&self) -> bool {
        self.hold.get()
    }

    /// Chapter 22: ends a transaction block: no more holding, and the
    /// open transaction, if any, committed.
    pub fn release(&mut self) -> Result<usize, StoreError> {
        self.hold.set(false);
        self.commit()
    }

    /// Commits the open transaction (spec 4.8.2, 12.1): every dirty page
    /// goes to the WAL, page order, then page 0 if the header changed;
    /// the last frame carries the commit marker and one sync of the WAL
    /// makes it durable. Returns the pool's pages it logged (page 0 not
    /// counted). Afterwards, a WAL of `checkpoint_frames` or more is
    /// checkpointed, still under the writer lock. A read transaction
    /// just ends.
    pub fn commit(&mut self) -> Result<usize, StoreError> {
        if self.hold.get() {
            return Ok(0);
        }
        if self.txn.get() != Txn::Write {
            self.end()?;
            return Ok(0);
        }
        let done = self.usable().and_then(|()| self.commit_frames());
        if done.is_err() {
            self.broken.set(true);
            self.end()?;
        }
        let n = done?;
        // Our own mark (a read that became a write) must not hold back
        // our own checkpoint.
        if let Some(m) = self.held_mark.take() {
            self.db.unlock(mark_byte(m), 1)?;
        }
        if let Some(file) = self.group.clone()
            && self.wal.borrow().unsynced()
            && let Some(n) = self.group_commit(&file, n)?
        {
            return Ok(n);
        }
        let mut result = Ok(n);
        if n > 0 {
            self.wrote.set(true);
            let frames = self.wal.borrow().committed();
            // The commit is durable already; a checkpoint that finds the
            // gate busy simply runs after a later commit.
            if frames >= self.checkpoint_frames {
                match self.checkpoint_locked(false, false) {
                    Ok(_) | Err(StoreError::Busy { .. }) => {}
                    Err(e) => result = Err(e),
                }
            }
        }
        self.trace(|| format!("commit, {} wal frames", self.wal_state().2));
        self.end()?;
        result
    }

    /// Chapter 22: the end of a commit with group commit (module
    /// `group`): the commit frame is written; the writer lock goes, then
    /// the sync, which another connection's may cover. When a checkpoint
    /// is due, the sync is made under the lock instead and None returned:
    /// `commit` goes on to checkpoint as it always did.
    fn group_commit(
        &self,
        file: &str,
        n: usize,
    ) -> Result<Option<usize>, StoreError> {
        if n > 0 {
            self.wrote.set(true);
        }
        let (generation, end) = {
            let w = self.wal.borrow();
            (w.generation(), w.committed())
        };
        group::written(file, generation, end);
        let due = end >= self.checkpoint_frames;
        if !due {
            self.trace(|| {
                format!("commit, {end} wal frames, sync after unlock")
            });
            self.end()?;
        }
        let wal = &self.wal;
        match group::durable(file, generation, end, || {
            wal.borrow_mut().sync_now()
        }) {
            Ok(true) => {}
            Ok(false) => self.wal.borrow_mut().synced_by_another(),
            Err(e) => {
                self.broken.set(true);
                if due {
                    self.end()?;
                }
                return Err(e);
            }
        }
        Ok((!due).then_some(n))
    }

    /// Ends the open transaction without keeping its changes: the pool
    /// forgets every page, the WAL forgets the transaction's frames (the
    /// next transaction writes over them), and the header is read again.
    pub fn rollback(&mut self) -> Result<(), StoreError> {
        if self.txn.get() == Txn::Write {
            self.pool.clear();
            self.generation.set(self.generation.get() + 1);
            let mut w = self.wal.borrow_mut();
            w.rollback();
            let h = read_header(&*self.db, &w, w.committed())?;
            *self.header.borrow_mut() = h;
            self.header_dirty.set(false);
            self.trace(|| "rollback".to_string());
        }
        self.end()
    }

    fn commit_frames(&mut self) -> Result<usize, StoreError> {
        let pending = self.wal.borrow().pending() > 0;
        let header_dirty = self.header_dirty.get();
        if !header_dirty && !pending && self.pool.dirty() == 0 {
            return Ok(0);
        }
        // Something must carry the commit marker: page 0 does when the
        // header changed, or when every change was already stolen.
        let with_header = header_dirty || self.pool.dirty() == 0;
        let db_pages = self.page_count();
        let Pager { pool, wal, .. } = self;
        let n = pool.flush(with_header, |pgno, page, last| {
            let mut w = wal.borrow_mut();
            if last {
                w.commit(pgno, page, db_pages)
            } else {
                w.write(pgno, page)
            }
        })?;
        if with_header {
            let page0 = {
                let mut h = self.header.borrow_mut();
                h.change_counter = h.change_counter.wrapping_add(1);
                h.writer_version = platodb_format::header::version_number();
                h.encode()
            };
            self.wal.borrow_mut().commit(0, &page0, db_pages)?;
            self.header_dirty.set(false);
        }
        Ok(n)
    }

    /// Copies committed frames into the database file and, if no
    /// reader uses the WAL, starts it over (spec 4.9). Takes the writer
    /// lock for the time it runs. Returns the pages copied.
    pub fn checkpoint(&mut self) -> Result<u32, StoreError> {
        if self.txn.get() != Txn::None {
            return Err(StoreError::InTransaction);
        }
        // A broken pager must not copy frames a failed sync may have
        // lost from the disk (chapter 8).
        self.usable()?;
        self.write_txn()?;
        let done = self.checkpoint_locked(false, false);
        self.end()?;
        done
    }

    /// The checkpoint proper, with the writer lock held and no mark of
    /// our own. Under the gate, find the oldest reader's mark; copy the
    /// frames up to it without the gate (readers that begin meanwhile
    /// take marks at the end of the WAL, past what is copied); then, if
    /// all is copied, look again under the gate and restart the WAL only
    /// if no reader holds a mark at all.
    /// `renew` starts a new generation even when the WAL holds no frame.
    fn checkpoint_locked(
        &self,
        truncate: bool,
        renew: bool,
    ) -> Result<u32, StoreError> {
        let committed = self.wal.borrow().committed();
        let oldest = self.oldest_reader(committed)?;
        let limit = oldest.unwrap_or(committed);
        let done = self.wal.borrow_mut().backfill(&*self.db, limit);
        if done.is_err() {
            self.broken.set(true);
        }
        let copied = done?;
        if let Some(m) = oldest {
            self.trace(|| {
                format!("checkpoint stops at frame {m}: a reader's snapshot")
            });
        }
        if limit < committed {
            return Ok(copied);
        }
        let wait = self.busy_timeout.max(GATE_WAIT);
        lock::take(&*self.db, GATE, Lock::Exclusive, wait, "the gate")?;
        let done =
            lock::oldest_mark(&*self.db, committed).and_then(|m| match m {
                None => self.wal.borrow_mut().restart(truncate, renew),
                Some(m) => {
                    self.trace(|| {
                        format!("wal not restarted: a reader at frame {m}")
                    });
                    Ok(())
                }
            });
        self.db.unlock(GATE, 1)?;
        if done.is_err() {
            self.broken.set(true);
        }
        done.map(|()| copied)
    }

    /// The oldest mark any reader holds, looked up under the gate.
    fn oldest_reader(&self, committed: u32) -> Result<Option<u32>, StoreError> {
        let wait = self.busy_timeout.max(GATE_WAIT);
        lock::take(&*self.db, GATE, Lock::Exclusive, wait, "the gate")?;
        let found = lock::oldest_mark(&*self.db, committed);
        self.db.unlock(GATE, 1)?;
        found
    }

    /// Closes the database. A pager that committed checkpoints, so the
    /// database file holds everything and the WAL is cut to its header,
    /// unless another connection is reading or writing. One that only
    /// read leaves the WAL as it found it. An open transaction is rolled
    /// back. Dropping a pager without closing it is a crash as far as
    /// the files are concerned; the operating system drops its locks.
    pub fn close(mut self) -> Result<(), StoreError> {
        self.hold.set(false);
        self.rollback()?;
        if self.wrote.get() && !self.broken.get() {
            match self.write_txn() {
                Ok(()) => {}
                Err(StoreError::Busy { .. }) => return Ok(()),
                Err(e) => return Err(e),
            }
            let done = self.checkpoint_locked(true, false);
            self.end()?;
            done?;
        }
        Ok(())
    }
}

/// The pool reads and writes pages through the pager (spec 13.1.1).
impl PageIo for Pager {
    fn read_page(
        &self,
        pgno: u32,
        buf: &mut PageBuf,
    ) -> Result<(), StoreError> {
        let w = self.wal.borrow();
        // A writer sees its own frames; a reader its snapshot (12.2).
        let mark = match self.txn.get() {
            Txn::Write => w.frames(),
            _ => self.mark.get(),
        };
        match w.find(pgno, mark) {
            Some(f) => {
                if self.pool.trace {
                    eprintln!("pager: page {pgno} is in wal frame {f}");
                }
                w.read(f, buf)
            }
            None => Ok(self.db.read_at(buf, page_offset(pgno))?),
        }
    }

    fn write_page(&self, pgno: u32, buf: &PageBuf) -> Result<(), StoreError> {
        let done = self.wal.borrow_mut().write(pgno, buf);
        if done.is_err() {
            self.broken.set(true);
        }
        done
    }
}
