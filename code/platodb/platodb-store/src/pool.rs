//! The buffer pool: a fixed number of page-sized frames, a table from page
//! number to frame, and a replacement policy. A caller gets a page as a
//! pin guard: while the guard lives the frame is pinned (never evicted)
//! and the page's bytes are borrowed straight from the frame, no copy.
//! The borrow checker ties every `&[u8]` taken from a guard to the
//! guard's lifetime, so no reference to a frame can outlive its pin.

use crate::StoreError;
use crate::evict::{Policy, Replacer};
use platodb_format::{PAGE_SIZE, page};
use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};

pub type PageBuf = [u8; PAGE_SIZE];

/// Where the pool reads pages from and writes changed pages to. The pager
/// implements it: reads look in the WAL first, and from chapter 6 on a
/// changed page is written only to the WAL, never to the database file
/// (the write-back rule, spec 13.1.1).
pub trait PageIo {
    fn read_page(&self, pgno: u32, buf: &mut PageBuf)
    -> Result<(), StoreError>;
    /// Writes page `pgno`, already sealed with its CRC32C.
    fn write_page(&self, pgno: u32, buf: &PageBuf) -> Result<(), StoreError>;
}

/// Bytes of bookkeeping per frame besides the page itself (the frame's
/// fields; the page table and the policy add a few more).
pub fn frame_overhead() -> usize {
    std::mem::size_of::<Frame>()
}

/// One slot of the pool. `pgno` 0 means empty: page 0, the file header,
/// is kept by the pager and never cached here.
pub struct Frame {
    data: RefCell<Box<PageBuf>>,
    pgno: Cell<u32>,
    pins: Cell<u32>,
    dirty: Cell<bool>,
}

/// Counts that do not depend on timing: the same workload gives the
/// same numbers on every machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub hits: u64,
    pub misses: u64,
    pub reads: u64,
    pub writes: u64,
    pub evictions: u64,
    pub dirty_evictions: u64,
}

/// A pinned page, read-only. Derefs to the page's 4096 bytes.
///
/// A slice taken from the guard cannot outlive it; this does not compile,
/// because `page` is dropped (and the frame unpinned) while `bytes` still
/// points into the frame:
///
/// ```compile_fail,E0505
/// # use platodb_store::{MemVfs, Options, Pager};
/// # use platodb_format::page::PageType;
/// # let vfs = MemVfs::new();
/// # let path = std::path::Path::new("a.db");
/// let pager = Pager::create(&vfs, path, Options::default()).unwrap();
/// drop(pager.allocate(PageType::Leaf).unwrap());
/// let page = pager.get(1).unwrap();
/// let bytes: &[u8] = &page[..16];
/// drop(page);
/// println!("{bytes:?}");
/// ```
///
/// Nor can a transaction commit while a guard is alive, since `commit`
/// needs the pager mutably:
///
/// ```compile_fail,E0502
/// # use platodb_store::{MemVfs, Options, Pager};
/// # use platodb_format::page::PageType;
/// # let vfs = MemVfs::new();
/// # let path = std::path::Path::new("a.db");
/// let mut pager = Pager::create(&vfs, path, Options::default()).unwrap();
/// let page = pager.allocate(PageType::Leaf).unwrap();
/// pager.commit().unwrap();
/// drop(page);
/// ```
pub struct PageRef<'a> {
    frame: &'a Frame,
    data: Ref<'a, Box<PageBuf>>,
}

/// A pinned page that the holder may change; the frame is marked dirty.
pub struct PageMut<'a> {
    frame: &'a Frame,
    data: RefMut<'a, Box<PageBuf>>,
}

impl PageRef<'_> {
    pub fn pgno(&self) -> u32 {
        self.frame.pgno.get()
    }
}

impl PageMut<'_> {
    pub fn pgno(&self) -> u32 {
        self.frame.pgno.get()
    }
}

impl Deref for PageRef<'_> {
    type Target = PageBuf;
    fn deref(&self) -> &PageBuf {
        &self.data
    }
}

impl Deref for PageMut<'_> {
    type Target = PageBuf;
    fn deref(&self) -> &PageBuf {
        &self.data
    }
}

impl DerefMut for PageMut<'_> {
    fn deref_mut(&mut self) -> &mut PageBuf {
        &mut self.data
    }
}

impl Drop for PageRef<'_> {
    fn drop(&mut self) {
        self.frame.pins.set(self.frame.pins.get() - 1);
    }
}

impl Drop for PageMut<'_> {
    fn drop(&mut self) {
        self.frame.pins.set(self.frame.pins.get() - 1);
    }
}

pub struct BufferPool {
    frames: Box<[Frame]>,
    table: RefCell<HashMap<u32, usize>>,
    free: RefCell<Vec<usize>>,
    replacer: RefCell<Box<dyn Replacer>>,
    stats: Cell<Stats>,
    policy: Policy,
    pub(crate) trace: bool,
}

impl BufferPool {
    /// All frames are allocated now: the pool's memory is fixed when the
    /// database opens and never grows with the workload.
    pub fn new(frames: usize, policy: Policy, trace: bool) -> BufferPool {
        let frames = frames.max(1);
        let all: Vec<Frame> = (0..frames)
            .map(|_| Frame {
                data: RefCell::new(Box::new([0u8; PAGE_SIZE])),
                pgno: Cell::new(0),
                pins: Cell::new(0),
                dirty: Cell::new(false),
            })
            .collect();
        BufferPool {
            frames: all.into_boxed_slice(),
            table: RefCell::new(HashMap::new()),
            free: RefCell::new((0..frames).rev().collect()),
            replacer: RefCell::new(policy.build(frames)),
            stats: Cell::new(Stats::default()),
            policy,
            trace,
        }
    }

    pub fn frames(&self) -> usize {
        self.frames.len()
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    pub fn stats(&self) -> Stats {
        self.stats.get()
    }

    pub fn reset_stats(&self) {
        self.stats.set(Stats::default());
    }

    fn count(&self, f: impl FnOnce(&mut Stats)) {
        let mut s = self.stats.get();
        f(&mut s);
        self.stats.set(s);
    }

    pub fn pinned(&self) -> usize {
        self.frames.iter().filter(|f| f.pins.get() > 0).count()
    }

    pub fn dirty(&self) -> usize {
        self.frames.iter().filter(|f| f.dirty.get()).count()
    }

    /// Forgets every cached page, dirty or not (chapter 7): at a
    /// rollback, and when another connection's commit may have made the
    /// cached copies stale. A pinned page here is a bug in the caller.
    pub fn clear(&self) {
        for f in self.frames.iter() {
            assert_eq!(f.pins.get(), 0, "page {} pinned", f.pgno.get());
            f.dirty.set(false);
            f.pgno.set(0);
        }
        self.table.borrow_mut().clear();
        *self.free.borrow_mut() = (0..self.frames.len()).rev().collect();
        *self.replacer.borrow_mut() = self.policy.build(self.frames.len());
    }

    /// Pins page `pgno` in a frame and returns the frame's index. With
    /// `load` false the page is new: the frame is zeroed, not read.
    fn fetch(
        &self,
        io: &dyn PageIo,
        pgno: u32,
        load: bool,
        scan: bool,
    ) -> Result<usize, StoreError> {
        if let Some(&i) = self.table.borrow().get(&pgno) {
            self.count(|s| s.hits += 1);
            // A scan passing a cached page says nothing about its future.
            if !scan {
                self.replacer.borrow_mut().hit(i);
            }
            self.frames[i].pins.set(self.frames[i].pins.get() + 1);
            return Ok(i);
        }
        self.count(|s| s.misses += 1);
        let i = self.empty_frame(io)?;
        let frame = &self.frames[i];
        let mut data = frame.data.borrow_mut();
        if load {
            self.count(|s| s.reads += 1);
            if self.trace {
                eprintln!("pager: read page {pgno} into frame {i}");
            }
            let read = io.read_page(pgno, &mut data);
            if let Err(e) = read.and_then(|()| {
                page::verify(&data[..], pgno).map_err(StoreError::from)
            }) {
                self.free.borrow_mut().push(i);
                return Err(e);
            }
        } else {
            data.fill(0);
        }
        drop(data);
        frame.pgno.set(pgno);
        frame.pins.set(1);
        frame.dirty.set(false);
        self.table.borrow_mut().insert(pgno, i);
        if scan {
            self.replacer.borrow_mut().loaded_once(i, pgno);
        } else {
            self.replacer.borrow_mut().loaded(i, pgno);
        }
        Ok(i)
    }

    /// A frame with no page in it: a never-used one, or the policy's
    /// victim after writing it back if it is dirty.
    fn empty_frame(&self, io: &dyn PageIo) -> Result<usize, StoreError> {
        if let Some(i) = self.free.borrow_mut().pop() {
            return Ok(i);
        }
        let pinned = |f: usize| self.frames[f].pins.get() > 0;
        let Some(i) = self.replacer.borrow_mut().victim(&pinned) else {
            return Err(StoreError::PoolFull {
                frames: self.frames.len(),
            });
        };
        let frame = &self.frames[i];
        let old = frame.pgno.get();
        let dirty = frame.dirty.get();
        if self.trace {
            let how = if dirty {
                " (dirty: write it first)"
            } else {
                ""
            };
            eprintln!("pager: evict page {old} from frame {i}{how}");
        }
        if dirty {
            // A steal: the page goes to the WAL as a frame of the open
            // transaction, never to the database file (spec 13.1.1).
            self.write_frame(io, frame)?;
            self.count(|s| s.dirty_evictions += 1);
        }
        self.count(|s| s.evictions += 1);
        self.table.borrow_mut().remove(&old);
        self.replacer.borrow_mut().evicted(i, old);
        frame.pgno.set(0);
        Ok(i)
    }

    fn write_frame(
        &self,
        io: &dyn PageIo,
        frame: &Frame,
    ) -> Result<(), StoreError> {
        let pgno = frame.pgno.get();
        let mut data = frame.data.borrow_mut();
        page::seal(&mut data[..], pgno);
        io.write_page(pgno, &data)?;
        frame.dirty.set(false);
        self.count(|s| s.writes += 1);
        if self.trace {
            eprintln!("pager: write page {pgno}");
        }
        Ok(())
    }

    pub fn get<'a>(
        &'a self,
        io: &dyn PageIo,
        pgno: u32,
        scan: bool,
    ) -> Result<PageRef<'a>, StoreError> {
        let frame = &self.frames[self.fetch(io, pgno, true, scan)?];
        let data = frame.data.try_borrow().unwrap_or_else(|_| {
            panic!("page {pgno} is borrowed for writing elsewhere")
        });
        Ok(PageRef { frame, data })
    }

    pub fn get_mut<'a>(
        &'a self,
        io: &dyn PageIo,
        pgno: u32,
        load: bool,
    ) -> Result<PageMut<'a>, StoreError> {
        let frame = &self.frames[self.fetch(io, pgno, load, false)?];
        let data = frame
            .data
            .try_borrow_mut()
            .unwrap_or_else(|_| panic!("page {pgno} is borrowed elsewhere"));
        frame.dirty.set(true);
        Ok(PageMut { frame, data })
    }

    /// Seals every dirty page and hands it to `write`, in page order,
    /// with `true` for the last one unless `more` says the caller writes
    /// another page after them. Takes `&mut self`: while any guard is
    /// alive the pool is borrowed, so this cannot even be called then.
    pub fn flush(
        &mut self,
        more: bool,
        mut write: impl FnMut(u32, &PageBuf, bool) -> Result<(), StoreError>,
    ) -> Result<usize, StoreError> {
        let mut dirty: Vec<&Frame> =
            self.frames.iter().filter(|f| f.dirty.get()).collect();
        dirty.sort_by_key(|f| f.pgno.get());
        let n = dirty.len();
        for (i, f) in dirty.iter().enumerate() {
            let pgno = f.pgno.get();
            let mut data = f.data.borrow_mut();
            page::seal(&mut data[..], pgno);
            if self.trace {
                eprintln!("pager: write page {pgno}");
            }
            write(pgno, &data, i + 1 == n && !more)?;
            f.dirty.set(false);
        }
        self.count(|s| s.writes += n as u64);
        Ok(n)
    }
}
