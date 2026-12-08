//! The write-ahead log (spec 4.8 to 4.10). Every changed page goes here
//! first, as a frame holding the whole page; a transaction commits when
//! the frame carrying its commit marker is durable. The database file is
//! written only by a checkpoint, which copies committed frames back.
//!
//! The index from page number to frames lives in memory and is rebuilt
//! by scanning the WAL whenever a database is opened (the plan's decision
//! 4: no shared memory, so the same code runs natively and in a browser).
//! Chapter 7: a connection brings its index up to date at the start of
//! every transaction (`refresh`), since another connection may have
//! committed or restarted the WAL; a checkpoint copies only the frames
//! every reader's snapshot already includes (`backfill`), and the WAL
//! starts over only when no reader uses it (`restart`).
//!
//! Chapter 8: every sync goes through the database's sync mode, a sync
//! that fails is reported as `StoreError::Sync` and never tried again,
//! and the file grows in steps of zeros written ahead of the frames
//! (`WAL_GROW`), so that a commit's sync finds blocks the file system
//! already maps and has no metadata to make durable.

use crate::StoreError;
use crate::vfs::{SyncMode, VfsFile};
use platodb_format::header::Header;
use platodb_format::page;
use platodb_format::wal::{
    FRAME_HEADER_LEN, FRAME_LEN, FrameHeader, WAL_HEADER_LEN, WalHeader,
    frame_crc, frame_offset,
};
use platodb_format::{FormatError, PAGE_SIZE};
use std::collections::HashMap;

/// Why the scan at open stopped (spec 4.10). Every reason but `End` means
/// the frames from there on are leftovers or were cut short by a crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The WAL is shorter than its header: nothing was ever logged.
    NoHeader,
    /// The header fails its checks (a crash while it was written).
    BadHeader(String),
    /// The file ends exactly after the last frame.
    End,
    /// The file ends inside this frame.
    Short(u32),
    /// The frame's salt is not the header's: an older generation.
    Salt(u32),
    /// The frame's number is not its position.
    Number(u32),
    /// The chained CRC32C does not match.
    Crc(u32),
    /// The page inside the frame fails its own checks.
    Page(u32),
    /// The frame header is all zeros: space written ahead (chapter 8).
    Empty(u32),
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stop::NoHeader => write!(f, "no header"),
            Stop::BadHeader(why) => write!(f, "bad header ({why})"),
            Stop::End => write!(f, "end of file"),
            Stop::Short(n) => write!(f, "frame {n} is cut short"),
            Stop::Salt(n) => write!(f, "frame {n} has an old salt"),
            Stop::Number(n) => write!(f, "frame {n} has the wrong number"),
            Stop::Crc(n) => write!(f, "frame {n} fails the crc chain"),
            Stop::Page(n) => write!(f, "frame {n} holds a damaged page"),
            Stop::Empty(n) => write!(f, "frame {n} is empty"),
        }
    }
}

/// What the scan at open found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// Frames that passed every check, committed or not.
    pub valid: u32,
    /// Frames up to and including the last commit frame: what is kept.
    pub committed: u32,
    pub commits: u32,
    pub stop: Stop,
}

/// Counts of what the WAL did, the same on every machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WalStats {
    pub frames: u64,
    pub overwritten: u64,
    pub rechained: u64,
    pub commits: u64,
    pub syncs: u64,
    pub checkpoints: u64,
    pub copied: u64,
    pub refreshes: u64,
    pub rescans: u64,
    /// Times the file grew by `WAL_GROW` frames of zeros.
    pub grown: u64,
    /// Chapter 22: commits made durable by another connection's sync
    /// (group commit), so without a sync of their own.
    pub shared: u64,
}

/// The WAL grows by this many frames of zeros at a time (about 1 MiB),
/// written for real, not just reserved: a sync over blocks the file
/// already holds commits no file system metadata. On ext4 that saves a
/// journal commit per commit (chapter 8; PostgreSQL's `wal_init_zero`
/// fills new WAL segments with zeros for the same reason).
pub const WAL_GROW: u32 = 256;

pub struct Wal {
    file: Option<Box<dyn VfsFile>>,
    hdr: WalHeader,
    /// The header is on disk and durable: frames may follow it.
    live: bool,
    /// The header was unreadable: cut the file to nothing first.
    reset: bool,
    /// Frames of this generation: committed, then the open transaction's.
    frames: u32,
    /// Frames up to and including the last commit frame.
    committed: u32,
    /// Page count after the last commit, 0 before any.
    db_pages: u32,
    crcs: Vec<u32>,
    /// Page number to the frames that hold it, oldest first.
    index: HashMap<u32, Vec<u32>>,
    /// For each commit: the frames up to its commit frame, and the page
    /// count it left (a checkpoint that stops at a reader's mark needs
    /// the size the database had there).
    commits: Vec<(u32, u32)>,
    /// Frames this connection has copied to the database file already.
    backfilled: u32,
    /// The earliest frame the open transaction overwrote: the chain must
    /// be recomputed from there before it commits.
    rechain_from: Option<u32>,
    stats: WalStats,
    trace: bool,
    sync: SyncMode,
    /// Bytes of the file known to be written (frames or zeros).
    written: u64,
    /// Chapter 22: a commit leaves its sync to the caller (group commit).
    defer: bool,
    /// A commit frame written and not yet synced (with `defer`).
    unsynced: bool,
}

/// The next salt: SplitMix64, so a restart never repeats the previous
/// generation's salt, and the bytes are the same on every machine.
pub fn next_salt(salt: u64) -> u64 {
    let mut z = salt.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl Wal {
    /// Opens the WAL in `file` and rebuilds its index (spec 4.10). `seed`
    /// gives the salt of a WAL that has no valid header yet.
    pub fn open(
        file: Option<Box<dyn VfsFile>>,
        seed: u64,
        trace: bool,
        sync: SyncMode,
    ) -> Result<(Wal, Recovery), StoreError> {
        let mut wal = Wal {
            file,
            hdr: WalHeader {
                seq: 0,
                salt: next_salt(seed),
            },
            live: false,
            reset: false,
            frames: 0,
            committed: 0,
            db_pages: 0,
            crcs: Vec::new(),
            index: HashMap::new(),
            commits: Vec::new(),
            backfilled: 0,
            rechain_from: None,
            stats: WalStats::default(),
            trace,
            sync,
            written: 0,
            defer: false,
            unsynced: false,
        };
        let r = wal.scan()?;
        if wal.trace {
            eprintln!(
                "wal: recovery: {} valid frames, {} commits, keeping {} \
                 frames; stopped: {}",
                r.valid, r.commits, r.committed, r.stop
            );
        }
        Ok((wal, r))
    }

    /// Scans the whole WAL, from nothing: what opening a database does,
    /// and what `refresh` does when the WAL started over.
    fn scan(&mut self) -> Result<Recovery, StoreError> {
        self.live = false;
        self.reset = false;
        self.frames = 0;
        self.committed = 0;
        self.db_pages = 0;
        self.backfilled = 0;
        self.rechain_from = None;
        self.forget_from(0);
        let mut r = Recovery {
            valid: 0,
            committed: 0,
            commits: 0,
            stop: Stop::NoHeader,
        };
        let Some(file) = &self.file else {
            return Ok(r);
        };
        let size = file.size()?;
        self.written = size;
        if size < WAL_HEADER_LEN as u64 {
            self.reset = size > 0;
            return Ok(r);
        }
        let mut hb = [0u8; WAL_HEADER_LEN];
        file.read_at(&mut hb, 0)?;
        self.hdr = match WalHeader::decode(&hb) {
            Ok(h) => h,
            Err(e) => {
                self.reset = true;
                r.stop = Stop::BadHeader(e.to_string());
                return Ok(r);
            }
        };
        self.live = true;
        self.scan_frames(0, r)
    }

    /// Reads frames from `from` on, as long as they are valid, and keeps
    /// those up to the last commit frame (spec 4.10).
    fn scan_frames(
        &mut self,
        from: u32,
        mut r: Recovery,
    ) -> Result<Recovery, StoreError> {
        let Some(file) = &self.file else {
            return Ok(r);
        };
        let size = file.size()?;
        let mut prev = self.prev_crc(from);
        let mut buf = vec![0u8; FRAME_LEN];
        let mut n = from;
        r.stop = loop {
            let off = frame_offset(n);
            if off == size {
                break Stop::End;
            }
            if off + FRAME_LEN as u64 > size {
                break Stop::Short(n);
            }
            file.read_at(&mut buf, off)?;
            if buf[..FRAME_HEADER_LEN].iter().all(|&b| b == 0) {
                break Stop::Empty(n);
            }
            let fh = FrameHeader::decode(&buf)?;
            let page = &buf[FRAME_HEADER_LEN..];
            if fh.salt != self.hdr.salt {
                break Stop::Salt(n);
            }
            if fh.frame != n {
                break Stop::Number(n);
            }
            if frame_crc(prev, &buf[..20], page) != fh.crc {
                break Stop::Crc(n);
            }
            if check_page(page, fh.pgno).is_err() {
                break Stop::Page(n);
            }
            prev = fh.crc;
            self.crcs.push(fh.crc);
            self.index.entry(fh.pgno).or_default().push(n);
            n += 1;
            if fh.commit != 0 {
                self.committed = n;
                self.db_pages = fh.commit;
                self.commits.push((n, fh.commit));
                r.commits += 1;
            }
        };
        r.valid = n;
        r.committed = self.committed;
        // Frames after the last commit belong to a transaction that never
        // committed: forget them, and the next frame goes over them.
        self.forget_from(self.committed);
        self.frames = self.committed;
        Ok(r)
    }

    /// Brings this connection's index up to the WAL on disk, at the start
    /// of a transaction (spec 12.2). If the header is the one we know, the
    /// scan goes on after our last commit frame; if the WAL started over,
    /// it begins again from frame 0. Returns whether the committed state
    /// changed, in which case cached pages may be stale.
    pub fn refresh(&mut self) -> Result<bool, StoreError> {
        let Some(file) = &self.file else {
            return Ok(false);
        };
        self.stats.refreshes += 1;
        let before = (self.live, self.hdr, self.committed);
        let mut hb = [0u8; WAL_HEADER_LEN];
        let same = self.live && file.size()? >= WAL_HEADER_LEN as u64 && {
            file.read_at(&mut hb, 0)?;
            WalHeader::decode(&hb).ok() == Some(self.hdr)
        };
        if same {
            let r = Recovery {
                valid: 0,
                committed: 0,
                commits: 0,
                stop: Stop::End,
            };
            self.forget_from(self.committed);
            self.frames = self.committed;
            self.scan_frames(self.committed, r)?;
        } else {
            self.stats.rescans += 1;
            self.scan()?;
        }
        let changed = before != (self.live, self.hdr, self.committed);
        if changed && self.trace {
            eprintln!(
                "wal: refresh: seq {}, {} frames committed{}",
                self.hdr.seq,
                self.committed,
                if same { "" } else { " (scanned again)" }
            );
        }
        Ok(changed)
    }

    /// Drops the open transaction's frames: they stay in the file, but
    /// the index forgets them and the next frame goes over them.
    pub fn rollback(&mut self) {
        self.forget_from(self.committed);
        self.frames = self.committed;
        self.rechain_from = None;
    }

    fn forget_from(&mut self, n: u32) {
        self.commits.retain(|&(end, _)| end <= n);
        self.crcs.truncate(n as usize);
        self.index.retain(|_, v| {
            v.retain(|&f| f < n);
            !v.is_empty()
        });
    }

    fn file(&self) -> Result<&dyn VfsFile, StoreError> {
        match &self.file {
            Some(f) => Ok(&**f),
            None => Err(StoreError::Io(std::io::Error::other(
                "the database has no WAL file",
            ))),
        }
    }

    pub fn header(&self) -> WalHeader {
        self.hdr
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn committed(&self) -> u32 {
        self.committed
    }

    /// Page count after the last commit in the WAL, 0 if none.
    pub fn db_pages(&self) -> u32 {
        self.db_pages
    }

    pub fn stats(&self) -> WalStats {
        self.stats
    }

    /// Frames written by the open transaction, not yet committed.
    pub fn pending(&self) -> u32 {
        self.frames - self.committed
    }

    /// The newest frame holding page `pgno` among the first `mark`
    /// frames (spec 4.8.4). A reader passes the WAL's committed length
    /// when it starts (its snapshot, chapter 7); the writer passes
    /// `frames()`, so it sees its own uncommitted frames.
    pub fn find(&self, pgno: u32, mark: u32) -> Option<u32> {
        let v = self.index.get(&pgno)?;
        let i = v.partition_point(|&f| f < mark);
        if i == 0 { None } else { Some(v[i - 1]) }
    }

    /// Reads the page held by frame `n`.
    pub fn read(&self, n: u32, buf: &mut [u8]) -> Result<(), StoreError> {
        let off = frame_offset(n) + FRAME_HEADER_LEN as u64;
        self.file()?.read_at(&mut buf[..PAGE_SIZE], off)?;
        Ok(())
    }

    /// Before the first frame of a generation: the header goes to disk
    /// and is synced on its own. Until it is durable, no frame may
    /// overwrite the previous generation's frames (spec 4.9).
    fn start(&mut self) -> Result<(), StoreError> {
        if self.live {
            return Ok(());
        }
        let file = self.file()?;
        if self.reset {
            // A header we could not read: we cannot know its salt, so
            // no old frame may stay behind the new header.
            file.set_size(0)?;
        }
        file.write_at(&self.hdr.encode(), 0)?;
        sync(file, self.sync, "WAL")?;
        if self.reset {
            self.written = 0;
        }
        self.written = self.written.max(WAL_HEADER_LEN as u64);
        self.stats.syncs += 1;
        self.live = true;
        self.reset = false;
        if self.trace {
            eprintln!(
                "wal: header seq {} salt {:016x}, synced",
                self.hdr.seq, self.hdr.salt
            );
        }
        Ok(())
    }

    /// Writes page `pgno` (already sealed) as a frame of the open
    /// transaction. A page this transaction already logged is written
    /// over its own frame, as SQLite does since 3.11.0, so a transaction
    /// that touches a page many times logs it once.
    pub fn write(&mut self, pgno: u32, page: &[u8]) -> Result<(), StoreError> {
        self.start()?;
        if let Some(f) = self.find(pgno, self.frames)
            && f >= self.committed
        {
            let off = frame_offset(f) + FRAME_HEADER_LEN as u64;
            self.file()?.write_at(page, off)?;
            self.rechain_from = Some(self.rechain_from.map_or(f, |r| r.min(f)));
            self.stats.overwritten += 1;
            if self.trace {
                eprintln!("wal: frame {f}: page {pgno} again (overwritten)");
            }
            return Ok(());
        }
        self.append(pgno, page, 0)
    }

    fn append(
        &mut self,
        pgno: u32,
        page: &[u8],
        commit: u32,
    ) -> Result<(), StoreError> {
        let n = self.frames;
        let prev = self.prev_crc(n);
        let fh = FrameHeader {
            pgno,
            commit,
            frame: n,
            salt: self.hdr.salt,
            crc: 0,
        };
        let mut buf = vec![0u8; FRAME_LEN];
        let crc = fh.encode(prev, page, &mut buf);
        self.grow(n)?;
        // One write per frame: header and page reach the file together.
        self.file()?.write_at(&buf, frame_offset(n))?;
        self.crcs.push(crc);
        self.index.entry(pgno).or_default().push(n);
        self.frames += 1;
        self.stats.frames += 1;
        if self.trace {
            let c = if commit > 0 {
                format!(" commit ({commit} pages)")
            } else {
                String::new()
            };
            eprintln!("wal: frame {n}: page {pgno}{c}");
        }
        Ok(())
    }

    /// Before frame `n` is written past the end of what the file holds:
    /// write `WAL_GROW` frames of zeros there first. The next sync makes
    /// the new size and blocks durable once, and the frames that follow
    /// are written over blocks that are already there (spec 4.8.2).
    fn grow(&mut self, n: u32) -> Result<(), StoreError> {
        let end = frame_offset(n) + FRAME_LEN as u64;
        if end <= self.written {
            return Ok(());
        }
        let to = frame_offset(n + WAL_GROW);
        let from = self.written.max(frame_offset(n));
        let zeros = vec![0u8; (to - from) as usize];
        self.file()?.write_at(&zeros, from)?;
        self.written = to;
        self.stats.grown += 1;
        if self.trace {
            eprintln!("wal: grown to {} frames of zeros", n + WAL_GROW);
        }
        Ok(())
    }

    fn prev_crc(&self, n: u32) -> u32 {
        if n == 0 {
            self.hdr.crc()
        } else {
            self.crcs[n as usize - 1]
        }
    }

    /// Recomputes the chain from the earliest overwritten frame: each
    /// frame's CRC covers its page, so the frames after an overwritten one
    /// carry CRCs that no longer match (SQLite's walRewriteChecksums).
    fn rechain(&mut self) -> Result<(), StoreError> {
        let Some(from) = self.rechain_from else {
            return Ok(());
        };
        let mut buf = vec![0u8; FRAME_LEN];
        for n in from..self.frames {
            let off = frame_offset(n);
            self.file()?.read_at(&mut buf, off)?;
            // Chapter 24: a CRC over bytes the disk misread would bless
            // them. The page's own checksum says whether the read was
            // true; if not, the chain stays to be redone.
            let pgno = u32::from_le_bytes(buf[..4].try_into().expect("4"));
            check_page(&buf[FRAME_HEADER_LEN..], pgno)?;
            let crc = frame_crc(
                self.prev_crc(n),
                &buf[..20],
                &buf[FRAME_HEADER_LEN..],
            );
            self.file()?.write_at(&crc.to_le_bytes(), off + 20)?;
            self.crcs[n as usize] = crc;
            self.stats.rechained += 1;
        }
        self.rechain_from = None;
        Ok(())
    }

    /// Ends the open transaction: the last frame carries the commit
    /// marker, `db_pages`, and one sync makes the whole transaction
    /// durable (spec 4.8.2). The commit frame is always appended, never
    /// written over an earlier one, so it is the transaction's last.
    pub fn commit(
        &mut self,
        pgno: u32,
        page: &[u8],
        db_pages: u32,
    ) -> Result<(), StoreError> {
        self.start()?;
        self.rechain()?;
        self.append(pgno, page, db_pages)?;
        if self.defer {
            self.unsynced = true;
        } else {
            sync(self.file()?, self.sync, "WAL")?;
            self.stats.syncs += 1;
        }
        self.stats.commits += 1;
        self.committed = self.frames;
        self.db_pages = db_pages;
        self.commits.push((self.committed, db_pages));
        if self.trace {
            if self.defer {
                eprintln!("wal: commit: {} frames, sync later", self.committed);
            } else {
                eprintln!("wal: sync: {} frames committed", self.committed);
            }
        }
        Ok(())
    }

    /// Chapter 22: commits leave their sync to the caller while `on`.
    pub fn set_deferred(&mut self, on: bool) {
        self.defer = on;
    }

    /// Chapter 22: whether a commit frame waits for its sync.
    pub fn unsynced(&self) -> bool {
        self.unsynced
    }

    /// Chapter 22: the generation, for group commit: (sequence, salt).
    pub fn generation(&self) -> (u32, u64) {
        (self.hdr.seq, self.hdr.salt)
    }

    /// Chapter 22: the sync a deferred commit left.
    pub fn sync_now(&mut self) -> Result<(), StoreError> {
        sync(self.file()?, self.sync, "WAL")?;
        self.stats.syncs += 1;
        self.unsynced = false;
        if self.trace {
            eprintln!("wal: sync: {} frames committed", self.committed);
        }
        Ok(())
    }

    /// Chapter 22: another connection's sync made the commit durable.
    pub fn synced_by_another(&mut self) {
        self.unsynced = false;
        self.stats.shared += 1;
    }

    /// Frames copied to the database file by this connection so far.
    pub fn backfilled(&self) -> u32 {
        self.backfilled
    }

    /// Copies into the database file the newest frame of every page among
    /// the first `limit` frames, which must end at a commit, then syncs
    /// the file (spec 4.9). `limit` is the oldest reader's mark: a reader
    /// reads a page from the file when its snapshot has no frame for it,
    /// so no page newer than its snapshot may reach the file. Frames
    /// this connection copied before are not copied again. Returns the
    /// pages copied.
    pub fn backfill(
        &mut self,
        db: &dyn VfsFile,
        limit: u32,
    ) -> Result<u32, StoreError> {
        if self.frames != self.committed {
            return Err(StoreError::Io(std::io::Error::other(
                "checkpoint inside a transaction",
            )));
        }
        let limit = limit.min(self.committed);
        if limit <= self.backfilled {
            return Ok(0);
        }
        let Some(&(_, pages)) =
            self.commits.iter().find(|&&(end, _)| end == limit)
        else {
            panic!("checkpoint limit {limit} is not the end of a commit");
        };
        let mut newest: Vec<(u32, u32)> = self
            .index
            .iter()
            .filter_map(|(&p, v)| {
                let i = v.partition_point(|&f| f < limit);
                let f = *v[..i].last()?;
                (f >= self.backfilled).then_some((p, f))
            })
            .collect();
        newest.sort_unstable();
        let mut buf = vec![0u8; PAGE_SIZE];
        for &(pgno, f) in &newest {
            self.read(f, &mut buf)?;
            // Chapter 24: the simulation found a read that returned wrong
            // bytes here copied into the file, and then the WAL, the
            // only good copy, started over. Check before copying.
            check_page(&buf, pgno)?;
            db.write_at(&buf, pgno as u64 * PAGE_SIZE as u64)?;
        }
        let len = pages as u64 * PAGE_SIZE as u64;
        if db.size()? < len {
            db.set_size(len)?;
        }
        // The database must hold every page before the WAL forgets them.
        sync(db, self.sync, "database file")?;
        let copied = newest.len() as u32;
        self.backfilled = limit;
        self.stats.syncs += 1;
        self.stats.checkpoints += 1;
        self.stats.copied += copied as u64;
        if self.trace {
            eprintln!(
                "wal: checkpoint: {copied} pages copied, frames up to {limit} \
                 of {}, database synced",
                self.committed
            );
        }
        Ok(copied)
    }

    /// Starts the WAL over with a new salt (spec 4.9). Only when every
    /// committed frame is in the database file and no reader uses the
    /// WAL: the caller holds the writer lock and the gate, and has looked
    /// for read marks. The new header is written and synced at once, so
    /// a reader that begins next sees an empty WAL. With `truncate`, the
    /// file is cut to the header. With `renew`, a new header is written
    /// even if the WAL holds no frame (chapter 8: after an open).
    pub fn restart(
        &mut self,
        truncate: bool,
        renew: bool,
    ) -> Result<(), StoreError> {
        assert_eq!(self.backfilled, self.committed, "restart before backfill");
        if self.file.is_none() {
            return Ok(());
        }
        if self.committed > 0 || (renew && self.live) {
            self.hdr = WalHeader {
                seq: self.hdr.seq.wrapping_add(1),
                salt: next_salt(self.hdr.salt),
            };
            self.live = false;
            self.frames = 0;
            self.committed = 0;
            self.db_pages = 0;
            self.backfilled = 0;
            self.forget_from(0);
        } else if !truncate {
            return Ok(());
        }
        self.start()?;
        if truncate {
            self.file()?.set_size(WAL_HEADER_LEN as u64)?;
            self.written = WAL_HEADER_LEN as u64;
        }
        Ok(())
    }
}

/// One sync, in the database's mode. Its error is `StoreError::Sync`, so
/// that nobody mistakes it for a write that could simply be tried again.
pub(crate) fn sync(
    file: &dyn VfsFile,
    mode: SyncMode,
    what: &'static str,
) -> Result<(), StoreError> {
    file.sync(mode).map_err(|e| StoreError::Sync(what, e))
}

/// The checks a page inside a frame must pass: its own CRC32C, or for
/// page 0 the file header's checks.
fn check_page(page: &[u8], pgno: u32) -> Result<(), FormatError> {
    if pgno == 0 {
        Header::decode(page).map(|_| ())
    } else {
        page::verify(page, pgno)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::{MemVfs, Vfs};
    use std::path::Path;

    fn page(pgno: u32, fill: u8) -> Vec<u8> {
        let mut p = vec![fill; PAGE_SIZE];
        page::seal(&mut p, pgno);
        p
    }

    fn wal(vfs: &MemVfs) -> (Wal, Recovery) {
        let f = match vfs.open(Path::new("w"), false) {
            Ok(f) => f,
            Err(_) => vfs.open(Path::new("w"), true).unwrap(),
        };
        Wal::open(Some(f), 1, false, SyncMode::Full).unwrap()
    }

    #[test]
    fn a_reader_sees_the_newest_frame_before_its_mark() {
        let vfs = MemVfs::new();
        let (mut w, _) = wal(&vfs);
        w.commit(5, &page(5, 1), 6).unwrap(); // frame 0
        w.commit(5, &page(5, 2), 6).unwrap(); // frame 1
        w.commit(7, &page(7, 3), 8).unwrap(); // frame 2
        assert_eq!(w.find(5, 1), Some(0)); // a snapshot taken after 1 frame
        assert_eq!(w.find(5, 3), Some(1));
        assert_eq!(w.find(7, 2), None);
        assert_eq!(w.find(9, 3), None);
    }

    #[test]
    fn a_page_logged_twice_in_a_transaction_takes_one_frame() {
        let vfs = MemVfs::new();
        let (mut w, _) = wal(&vfs);
        w.write(3, &page(3, 1)).unwrap();
        w.write(4, &page(4, 1)).unwrap();
        w.write(3, &page(3, 2)).unwrap(); // over frame 0
        w.commit(0, &Header::new().encode(), 5).unwrap();
        assert_eq!((w.frames(), w.stats().overwritten), (3, 1));
        assert_eq!(w.stats().rechained, 2); // frames 0 and 1
        let (w2, r) = wal(&vfs);
        assert_eq!((r.committed, r.stop.clone()), (3, Stop::Empty(3)));
        let mut buf = vec![0u8; PAGE_SIZE];
        w2.read(w2.find(3, 3).unwrap(), &mut buf).unwrap();
        assert_eq!(buf[100], 2);
    }

    #[test]
    fn the_scan_keeps_committed_frames_only() {
        let vfs = MemVfs::new();
        let (mut w, _) = wal(&vfs);
        w.commit(1, &page(1, 1), 2).unwrap();
        w.write(1, &page(1, 2)).unwrap(); // never committed
        let (w2, r) = wal(&vfs);
        assert_eq!((r.valid, r.committed, r.commits), (2, 1, 1));
        assert_eq!(w2.frames(), 1);
        // One flipped byte in the committed frame's page ends the WAL
        // before it.
        let f = vfs.open(Path::new("w"), false).unwrap();
        f.write_at(&[9], frame_offset(0) + 24 + 100).unwrap();
        let (_, r) = wal(&vfs);
        assert_eq!((r.committed, r.stop), (0, Stop::Crc(0)));
    }
}
