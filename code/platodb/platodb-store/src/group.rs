//! Chapter 22: group commit among the connections of one process (a
//! server's sessions). A connection with `Options::group_commit` writes
//! its commit frame under the writer lock, as always, but releases the
//! lock before the sync that makes the commit durable, and only then
//! waits for that sync. The syncs take turns under one mutex: the first
//! connection to get it syncs the WAL with every commit frame written so
//! far, its own and the ones written while it waited; the connections
//! behind it find their frames durable already and return without a
//! sync of their own. A commit is reported only after its frames are
//! durable, so a crash loses no commit that was reported. A commit
//! frame written later is durable only with every frame before it (a
//! WAL is read in order, and stops at the first frame that fails its
//! checks), so a transaction never survives one it read from.
use crate::StoreError;
use std::sync::Mutex;

/// What one WAL generation (its sequence number and salt) of one file
/// has had written and synced, in frames.
struct Entry {
    file: String,
    generation: (u32, u64),
    written: u32,
    durable: u32,
}

/// The counts, held only for a moment: a committer records what it
/// wrote here under the writer lock, and must not wait for a sync to
/// do so.
static GROUP: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Held across a sync: the syncs take turns.
static SYNC: Mutex<()> = Mutex::new(());

/// The entries kept: one per file and generation, the oldest dropped.
const KEEP: usize = 16;

fn entry<'a>(
    list: &'a mut Vec<Entry>,
    file: &str,
    generation: (u32, u64),
) -> &'a mut Entry {
    let at = list
        .iter()
        .position(|e| e.file == file && e.generation == generation);
    let i = match at {
        Some(i) => i,
        None => {
            if list.len() >= KEEP {
                list.remove(0);
            }
            list.push(Entry {
                file: file.to_string(),
                generation,
                written: 0,
                durable: 0,
            });
            list.len() - 1
        }
    };
    &mut list[i]
}

/// Called under the writer lock, after a commit frame: the WAL of `file`
/// holds `end` frames of `generation` that a sync would make durable.
pub(crate) fn written(file: &str, generation: (u32, u64), end: u32) {
    if let Ok(mut list) = GROUP.lock() {
        let e = entry(&mut list, file, generation);
        e.written = e.written.max(end);
    }
}

fn poisoned<T>(_: T) -> StoreError {
    StoreError::Io(std::io::Error::other("group commit"))
}

/// Waits until the first `end` frames are durable. Returns true if this
/// call synced (it led a group), false if another connection's sync
/// covered them.
pub(crate) fn durable(
    file: &str,
    generation: (u32, u64),
    end: u32,
    sync: impl FnOnce() -> Result<(), StoreError>,
) -> Result<bool, StoreError> {
    // The connections that commit while a sync runs wait here, and
    // most then find their frames covered by the next one.
    let _turn = SYNC.lock().map_err(poisoned)?;
    let target = {
        let mut list = GROUP.lock().map_err(poisoned)?;
        let e = entry(&mut list, file, generation);
        if e.durable >= end {
            return Ok(false);
        }
        e.written.max(end)
    };
    sync()?;
    let mut list = GROUP.lock().map_err(poisoned)?;
    let e = entry(&mut list, file, generation);
    e.durable = e.durable.max(target);
    Ok(true)
}
