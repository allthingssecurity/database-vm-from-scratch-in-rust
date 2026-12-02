//! platodb's storage layer. Chapter 4: the `Vfs` that hides the operating
//! system (or the browser), the pager that reads and writes whole pages
//! with their checksums, and the buffer pool that keeps a bounded number
//! of them in memory. Chapter 5 builds the B+tree on top: slotted nodes,
//! overflow pages, the free list, cursors, and a checker for all of it.
//!
//! No `unsafe` yet: std's positioned I/O needs none. Chapter 7 adds the
//! byte-range locks that do, inside `os` only.
#![forbid(unsafe_code)]

pub mod btree;
pub mod check;
pub mod cursor;
mod error;
pub mod evict;
pub mod node;
pub mod os;
pub mod pager;
pub mod pool;
pub mod vfs;

pub use btree::{BTree, Tuning};
pub use cursor::{Cursor, Seek};
pub use error::StoreError;
pub use evict::Policy;
pub use os::OsVfs;
pub use pager::{Options, Pager};
pub use pool::{PageMut, PageRef, Stats};
pub use vfs::{FaultVfs, MemVfs, Vfs, VfsFile};

/// Where page `pgno` starts in the database file.
pub(crate) fn page_offset(pgno: u32) -> u64 {
    pgno as u64 * platodb_format::PAGE_SIZE as u64
}
