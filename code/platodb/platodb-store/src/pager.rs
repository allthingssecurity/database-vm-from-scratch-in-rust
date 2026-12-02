//! The pager: a database file seen as numbered pages. It owns the file
//! (through a `Vfs`), the header on page 0 and the buffer pool, and it is
//! the only code that reads or writes the database file.

use crate::evict::Policy;
use crate::pool::{BufferPool, PageMut, PageRef, Stats};
use crate::vfs::{Vfs, VfsFile};
use crate::{StoreError, page_offset};
use platodb_format::header::{Access, Header};
use platodb_format::page::{PAGE_HEADER_LEN, PageHeader, PageType};
use platodb_format::{FormatError, PAGE_SIZE};
use std::cell::{Cell, RefCell};
use std::path::Path;

/// How to open a database.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Frames in the buffer pool, each one page of 4096 bytes.
    pub frames: usize,
    pub policy: Policy,
    /// Print what the pager does on stderr (PLATODB_TRACE=pager).
    pub trace: bool,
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
        }
    }
}

pub struct Pager {
    file: Box<dyn VfsFile>,
    header: RefCell<Header>,
    header_dirty: Cell<bool>,
    pool: BufferPool,
    access: Access,
    /// Raised by every change to a page; a cursor that sees it move
    /// finds its place again by key (chapter 5).
    generation: Cell<u64>,
}

/// Page numbers a free-list trunk page holds (spec 4.6).
pub const TRUNK_CAPACITY: usize = (PAGE_SIZE - PAGE_HEADER_LEN) / 4;

impl Pager {
    /// Creates a new database file: page 0 and nothing else.
    pub fn create(
        vfs: &dyn Vfs,
        path: &Path,
        opts: Options,
    ) -> Result<Pager, StoreError> {
        let file = vfs.open(path, true)?;
        let header = Header::new();
        file.write_at(&header.encode(), 0)?;
        file.sync()?;
        Ok(Pager::with(file, header, Access::ReadWrite, opts))
    }

    /// Opens an existing file and checks its header (spec 4.2, 4.13).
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
        if size < page_offset(header.page_count) {
            return Err(StoreError::Format(FormatError::Truncated {
                what: "database file",
                offset: size as usize,
            }));
        }
        Ok(Pager::with(file, header, access, opts))
    }

    fn with(
        file: Box<dyn VfsFile>,
        header: Header,
        access: Access,
        o: Options,
    ) -> Pager {
        Pager {
            file,
            header: RefCell::new(header),
            header_dirty: Cell::new(false),
            pool: BufferPool::new(o.frames, o.policy, o.trace),
            access,
            generation: Cell::new(0),
        }
    }

    pub fn header(&self) -> Header {
        self.header.borrow().clone()
    }

    pub fn file_size(&self) -> Result<u64, StoreError> {
        Ok(self.file.size()?)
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
        self.pool.get(&*self.file, pgno, false)
    }

    /// Page `pgno` for a scan that reads it once: if it has to be read
    /// from the file, it is the first page to leave the pool again, and
    /// if it is already cached, the scan does not count as a use.
    pub fn get_once(&self, pgno: u32) -> Result<PageRef<'_>, StoreError> {
        self.check(pgno)?;
        self.pool.get(&*self.file, pgno, true)
    }

    /// Page `pgno`, pinned, for changing.
    pub fn get_mut(&self, pgno: u32) -> Result<PageMut<'_>, StoreError> {
        self.writable()?;
        self.check(pgno)?;
        self.generation.set(self.generation.get() + 1);
        self.pool.get_mut(&*self.file, pgno, true)
    }

    fn writable(&self) -> Result<(), StoreError> {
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

    /// Changes the header; it is written by the next flush.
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
        let mut page = self.pool.get_mut(&*self.file, pgno, false)?;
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

    /// Writes every dirty page, then the header with the change counter
    /// raised, then asks the Vfs to make it durable. No crash safety yet:
    /// a crash halfway leaves a mix of old and new pages (chapter 6).
    pub fn flush(&mut self) -> Result<usize, StoreError> {
        let written = self.pool.flush(&*self.file)?;
        if written > 0 || self.header_dirty.get() {
            let mut h = self.header.borrow_mut();
            h.change_counter = h.change_counter.wrapping_add(1);
            h.writer_version = platodb_format::header::version_number();
            self.file.write_at(&h.encode(), 0)?;
            self.header_dirty.set(false);
            if self.pool.trace {
                eprintln!("pager: write page 0 (header)");
            }
        }
        self.file.sync()?;
        Ok(written)
    }
}
