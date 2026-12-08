//! The lock region (spec 4.7) and waiting for a lock (spec 12.5).
//!
//! Every lock is a byte-range lock on the database file, on bytes far
//! beyond the largest database there can be (2^32 pages of 4 KiB is
//! 16 TiB): no lock ever covers a byte of data, which matters on Windows,
//! where a locked byte cannot be read through another handle.
//!
//! ```text
//! offset from LOCK_BASE   bytes   held by
//!   0                     1       the writer (exclusive)
//!   1                     1       the gate: shared by a reader taking its
//!                                 mark, exclusive by a checkpoint that
//!                                 looks for marks or restarts the WAL
//!  16 + m                 1       a reader whose snapshot is the first m
//!                                 frames of the WAL (shared)
//! ```

use crate::StoreError;
use crate::vfs::{Lock, VfsFile};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Chapter 22: the writer lock released by a connection of this process
/// (a server's sessions are connections of one process): a count of the
/// releases, and a condition variable that wakes the connections waiting
/// in `take` at once instead of at their next try. Connections in other
/// processes still find the lock free at their next try.
static RELEASES: Mutex<u64> = Mutex::new(0);
static RELEASED: Condvar = Condvar::new();

/// Chapter 22: called after this process released the writer lock.
pub fn released() {
    if let Ok(mut n) = RELEASES.lock() {
        *n += 1;
    }
    RELEASED.notify_all();
}

fn releases() -> u64 {
    RELEASES.lock().map_or(0, |n| *n)
}

/// Waits `d`, or less if this process releases the writer lock after
/// the count `seen`.
fn pause(seen: u64, d: Duration) {
    match RELEASES.lock() {
        Ok(g) => {
            let _ = RELEASED.wait_timeout_while(g, d, |n| *n == seen);
        }
        Err(_) => std::thread::sleep(d),
    }
}

/// 64 TiB: four times the largest database file.
pub const LOCK_BASE: u64 = 1 << 46;
pub const WRITER: u64 = LOCK_BASE;
pub const GATE: u64 = LOCK_BASE + 1;
pub const READ_MARKS: u64 = LOCK_BASE + 16;

/// The byte a reader with mark `m` holds.
pub fn mark_byte(m: u32) -> u64 {
    READ_MARKS + m as u64
}

/// The waits between tries, in milliseconds: SQLite's busy handler uses
/// the same growing steps (`sqliteDefaultBusyCallback`).
const DELAYS: [u64; 12] = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100];

/// Tries to take a lock until it succeeds or `timeout` has passed; with
/// a timeout of zero it tries once. `what` names the lock in the error.
pub fn take(
    file: &dyn VfsFile,
    start: u64,
    kind: Lock,
    timeout: Duration,
    what: &'static str,
) -> Result<(), StoreError> {
    // Chapter 20: the first try comes before the clock is read. Where no
    // handle ever holds a conflicting lock (one connection per file, as
    // in the browser) the clock is never needed, and wasm32-unknown-
    // unknown has none: there Instant::now() panics.
    let mut seen = releases();
    if file.try_lock(start, 1, kind)? {
        return Ok(());
    }
    let begun = Instant::now();
    let mut i = 0;
    loop {
        let waited = begun.elapsed();
        if waited >= timeout {
            return Err(StoreError::Busy { what });
        }
        let step = Duration::from_millis(DELAYS[i.min(DELAYS.len() - 1)]);
        pause(seen, step.min(timeout - waited));
        seen = releases();
        i += 1;
        if file.try_lock(start, 1, kind)? {
            return Ok(());
        }
    }
}

/// The smallest mark any reader holds, if one holds a mark below `limit`
/// (spec 4.9). Asked with the gate held exclusively, so no reader can
/// take a new mark meanwhile; marks may only go away. It finds the
/// answer with a binary search of exclusive test locks over
/// `[READ_MARKS, READ_MARKS + m)`, about 32 tries at most.
pub fn oldest_mark(
    file: &dyn VfsFile,
    limit: u32,
) -> Result<Option<u32>, StoreError> {
    // Is any mark in 0..=m held? A test lock that succeeds is released
    // at once; one that fails changes nothing.
    let held_up_to = |m: u32| -> Result<bool, StoreError> {
        let len = m as u64 + 1;
        if file.try_lock(READ_MARKS, len, Lock::Exclusive)? {
            file.unlock(READ_MARKS, len)?;
            Ok(false)
        } else {
            Ok(true)
        }
    };
    if !held_up_to(limit)? {
        return Ok(None);
    }
    let (mut lo, mut hi) = (0u32, limit);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if held_up_to(mid)? {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(Some(lo))
}
