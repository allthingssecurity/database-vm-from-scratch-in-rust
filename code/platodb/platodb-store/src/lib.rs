//! platodb's storage layer. Chapter 4: the `Vfs` that hides the operating
//! system (or the browser), the pager that reads and writes whole pages
//! with their checksums, and the buffer pool that keeps a bounded number
//! of them in memory. Chapter 5 builds the B+tree on top: slotted nodes,
//! overflow pages, the free list, cursors, and a checker for all of it.
//! Chapter 6 adds the write-ahead log: every change goes to the WAL
//! first, commits are one sync, and opening a database recovers.
//!
//! Chapter 7 adds transactions: snapshots for readers, one writer, and
//! byte-range locks so that connections in several processes can share
//! a file. The locks need the operating system's own calls, so the
//! module `os` is the one place with `unsafe`; everything else denies it.
//!
//! Chapter 8 makes a commit durable on every disk: sync modes per
//! platform, a sync of the directory after a file is created, a WAL
//! written ahead with zeros, and a failed sync that stops the pager.
//!
//! Chapter 12 gives the trees names: the catalog, a tree of its own,
//! maps each keyspace's name to its root page and its schema.
//!
//! Chapter 19 keeps a keyspace's rows a second time, column by column
//! (`columns`), compressed in chunks of a column copy.
#![deny(unsafe_code)]

pub mod btree;
pub mod catalog;
pub mod check;
pub mod columns;
pub mod cursor;
mod error;
pub mod evict;
mod group;
pub mod lock;
pub mod node;
pub mod os;
pub mod pager;
pub mod pool;
pub mod txn;
pub mod vfs;
pub mod wal;

pub use btree::{BTree, Tuning};
pub use cursor::{Cursor, Parked, Seek};
pub use error::StoreError;
pub use evict::Policy;
pub use os::OsVfs;
pub use pager::{Options, Pager, Txn, wal_path};
pub use pool::{PageMut, PageRef, Stats};
pub use txn::Connection;
pub use vfs::{CrashCounts, FaultVfs, Lock, MemVfs, SyncMode, Vfs, VfsFile};
pub use wal::{Recovery, Stop, WalStats};

/// Where page `pgno` starts in the database file.
pub(crate) fn page_offset(pgno: u32) -> u64 {
    pgno as u64 * platodb_format::PAGE_SIZE as u64
}
