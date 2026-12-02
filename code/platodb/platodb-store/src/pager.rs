//! The pager: a database file seen as numbered pages. It owns the file
//! (through a `Vfs`), the header on page 0 and the buffer pool, and it is
//! the only code that reads or writes the database file.

use crate::evict::Policy;
use crate::pool::{BufferPool, PageBuf, PageIo, PageMut, PageRef, Stats};
use crate::vfs::{Vfs, VfsFile};
use crate::wal::{Recovery, Wal, WalStats};
use crate::{StoreError, page_offset};
use platodb_format::header::{Access, Header};
use platodb_format::page::{PAGE_HEADER_LEN, PageHeader, PageType};
use platodb_format::wal::WalHeader;
use platodb_format::{FormatError, PAGE_SIZE};
use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};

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
    /// Checkpoint after a commit that leaves at least this many frames
    /// in the WAL; SQLite's default is 1,000 pages too.
    pub checkpoint_frames: u32,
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
            checkpoint_frames: 1000,
        }
    }
}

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
    /// A write or a sync failed. What reached the disk is unknown, so
    /// the pager refuses all further work; reopening recovers from the
    /// WAL (chapter 8 tells the fsync story behind this rule).
    broken: Cell<bool>,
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

/// Opens the WAL if it exists; a writable database gets a new, empty one.
fn open_wal(
    vfs: &dyn Vfs,
    db: &Path,
    create: bool,
) -> Result<Option<Box<dyn VfsFile>>, StoreError> {
    let path = wal_path(db);
    match vfs.open(&path, false) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
            Ok(Some(vfs.open(&path, true)?))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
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
        file.sync()?;
        let wal = open_wal(vfs, path, true)?;
        if let Some(w) = &wal {
            w.set_size(0)?;
        }
        Pager::with(file, wal, header, Access::ReadWrite, opts)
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
        let wal = open_wal(vfs, path, access == Access::ReadWrite)?;
        Pager::with(file, wal, header, access, opts)
    }

    fn with(
        db: Box<dyn VfsFile>,
        wal: Option<Box<dyn VfsFile>>,
        file_header: Header,
        access: Access,
        o: Options,
    ) -> Result<Pager, StoreError> {
        let seed = file_header.change_counter as u64;
        let (wal, recovery) = Wal::open(wal, seed, o.trace_wal)?;
        // The header is page 0: its newest committed frame, if the WAL
        // has one, else the database file's.
        let header = match wal.find(0, wal.committed()) {
            Some(f) => {
                let mut p = vec![0u8; PAGE_SIZE];
                wal.read(f, &mut p)?;
                Header::decode(&p)?.0
            }
            None => file_header,
        };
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
            broken: Cell::new(false),
        })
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
        self.check(pgno)?;
        self.pool.get(self, pgno, false)
    }

    /// Page `pgno` for a scan that reads it once: if it has to be read
    /// from the file, it is the first page to leave the pool again, and
    /// if it is already cached, the scan does not count as a use.
    pub fn get_once(&self, pgno: u32) -> Result<PageRef<'_>, StoreError> {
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

    fn writable(&self) -> Result<(), StoreError> {
        self.usable()?;
        match self.access {
            Access::ReadOnly => Err(StoreError::ReadOnly),
            Access::ReadWrite => Ok(()),
        }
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

    /// Commits the open transaction (spec 4.8.2): every dirty page goes to
    /// the WAL, page order, then page 0 if the header changed; the last
    /// frame carries the commit marker and one sync of the WAL makes it
    /// durable. Returns the pool's pages it logged (page 0 not counted).
    /// Afterwards, a WAL of `checkpoint_frames` or more is checkpointed.
    pub fn commit(&mut self) -> Result<usize, StoreError> {
        self.writable()?;
        let done = self.commit_frames();
        if done.is_err() {
            self.broken.set(true);
        }
        let n = done?;
        if n > 0 {
            self.wrote.set(true);
            let frames = self.wal.borrow().committed();
            if frames >= self.checkpoint_frames {
                self.checkpoint()?;
            }
        }
        Ok(n)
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

    /// Copies the committed frames into the database file and restarts
    /// the WAL (spec 4.9). Returns the pages copied.
    pub fn checkpoint(&mut self) -> Result<u32, StoreError> {
        self.checkpoint_with(false)
    }

    fn checkpoint_with(&mut self, truncate: bool) -> Result<u32, StoreError> {
        self.writable()?;
        if self.pool.dirty() > 0 {
            return Err(StoreError::Io(io::Error::other(
                "checkpoint inside a transaction",
            )));
        }
        let done = self.wal.borrow_mut().checkpoint(&*self.db, truncate);
        if done.is_err() {
            self.broken.set(true);
        }
        done
    }

    /// Closes the database. A pager that committed checkpoints, so the
    /// database file holds everything and the WAL is cut to its header.
    /// One that only read leaves the WAL as it found it. Dropping a pager
    /// without closing it is a crash as far as the files are concerned.
    pub fn close(mut self) -> Result<(), StoreError> {
        if self.wrote.get() && !self.broken.get() {
            self.checkpoint_with(true)?;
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
        match w.find(pgno, w.frames()) {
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
