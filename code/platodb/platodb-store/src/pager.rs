//! The pager: a database file seen as numbered pages. It owns the file
//! (through a `Vfs`), the header on page 0 and the buffer pool, and it is
//! the only code that reads or writes the database file.

use crate::evict::Policy;
use crate::pool::{BufferPool, PageMut, PageRef, Stats};
use crate::vfs::{Vfs, VfsFile};
use crate::{StoreError, page_offset};
use platodb_format::header::{Access, Header};
use platodb_format::page::{PageHeader, PageType};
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
}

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
        if self.access == Access::ReadOnly {
            return Err(StoreError::ReadOnly);
        }
        self.check(pgno)?;
        self.pool.get_mut(&*self.file, pgno, true)
    }

    /// A new page at the end of the file, with an empty page header of
    /// type `ty`. It exists only in its frame until it is written back.
    /// (Chapter 5 takes pages from the free list first.)
    pub fn allocate(&self, ty: PageType) -> Result<PageMut<'_>, StoreError> {
        if self.access == Access::ReadOnly {
            return Err(StoreError::ReadOnly);
        }
        let pgno = {
            let mut h = self.header.borrow_mut();
            h.page_count += 1;
            h.page_count - 1
        };
        self.header_dirty.set(true);
        let mut page = self.pool.get_mut(&*self.file, pgno, false)?;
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
