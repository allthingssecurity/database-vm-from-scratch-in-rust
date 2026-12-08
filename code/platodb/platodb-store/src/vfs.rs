//! The `Vfs`: everything platodb asks of a file system (spec 13.1). The
//! pager only ever reads and writes whole pages at an offset, asks for the
//! size, changes the size and asks for durability. That is small enough
//! to implement on a POSIX file, a Windows file, a block of memory and,
//! in chapter 20, the browser's OPFS. Chapter 7 adds byte-range locks,
//! so that several connections, in one process or many, can share a
//! database (spec 13.1.2). Chapter 8 says what `sync` means: a mode
//! chosen per database (spec 12.4), and a sync of the directory after a
//! file is created.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// An open file. Offsets are absolute: no call moves a shared cursor, so
/// two readers of one file cannot disturb each other.
pub trait VfsFile {
    /// Fills `buf` from `off`, or fails; a short read is an error.
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()>;
    /// Writes all of `buf` at `off`, growing the file if needed.
    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()>;
    fn size(&self) -> io::Result<u64>;
    fn set_size(&self, len: u64) -> io::Result<()>;
    /// Makes what was written durable, as far as `mode` asks (spec
    /// 12.4). An error means nobody knows what reached the disk: the
    /// caller MUST NOT try again and trust the answer (spec 13.1.3).
    fn sync(&self, mode: SyncMode) -> io::Result<()>;
    /// Tries to lock `len` bytes from `start` without waiting: `Ok(true)`
    /// if this handle now holds the lock, `Ok(false)` if another handle
    /// (in this process or another) holds a lock that conflicts. Locks
    /// belong to the handle, not to the process (spec 13.1.2). The bytes
    /// need not exist. A Vfs without locks says yes to everything, which
    /// is right for one connection per file and wrong for more.
    fn try_lock(&self, start: u64, len: u64, kind: Lock) -> io::Result<bool> {
        let _ = (start, len, kind);
        Ok(true)
    }
    /// Releases exactly a range this handle locked before.
    fn unlock(&self, start: u64, len: u64) -> io::Result<()> {
        let _ = (start, len);
        Ok(())
    }
}

/// The two kinds of byte-range lock: many handles may hold a shared lock
/// on the same bytes, an exclusive lock excludes every other handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    Shared,
    Exclusive,
}

/// What a sync asks of the platform (spec 12.4). The names say what a
/// commit survives; `os.rs` maps each one to a call per platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncMode {
    /// Survives a power cut, if the device keeps its promises: fdatasync
    /// on Linux, F_FULLFSYNC on macOS, FlushFileBuffers on Windows.
    #[default]
    Full,
    /// macOS: F_BARRIERFSYNC, writes stay in order but the newest commits
    /// may be lost at a power cut. Elsewhere the same as `Full`.
    Barrier,
    /// The plain fsync(2) of the platform: durable on Linux (and slower
    /// than fdatasync), only as far as the drive's cache on macOS.
    Fsync,
    /// No sync at all: a commit survives the process, not the machine.
    Off,
}

impl SyncMode {
    pub fn parse(s: &str) -> Option<SyncMode> {
        Some(match s {
            "full" => SyncMode::Full,
            "barrier" => SyncMode::Barrier,
            "fsync" => SyncMode::Fsync,
            "off" => SyncMode::Off,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            SyncMode::Full => "full",
            SyncMode::Barrier => "barrier",
            SyncMode::Fsync => "fsync",
            SyncMode::Off => "off",
        }
    }
}

pub trait Vfs {
    /// Opens a file; with `create`, makes a new one and fails if it
    /// exists.
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>>;
    /// Makes the directory holding `path` durable, so that a file just
    /// created there is still there after a power cut (spec 13.1.3).
    fn sync_dir(&self, path: &Path, mode: SyncMode) -> io::Result<()> {
        let _ = (path, mode);
        Ok(())
    }
}

/// Files that live in memory, for tests and for `:memory:` databases.
/// Clones share the same files.
#[derive(Clone, Default)]
pub struct MemVfs {
    files: Arc<Mutex<HashMap<PathBuf, Shared>>>,
}

/// One in-memory file, shared by every handle open on it.
type Shared = Arc<Mutex<Vec<u8>>>;

struct MemFile(Shared);

impl MemVfs {
    pub fn new() -> MemVfs {
        MemVfs::default()
    }
}

impl Vfs for MemVfs {
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>> {
        let mut files = self.files.lock().expect("lock");
        match (files.get(path), create) {
            (Some(_), true) => Err(io::ErrorKind::AlreadyExists.into()),
            (Some(f), false) => Ok(Box::new(MemFile(f.clone()))),
            (None, false) => Err(io::ErrorKind::NotFound.into()),
            (None, true) => {
                let f = Arc::new(Mutex::new(Vec::new()));
                files.insert(path.to_path_buf(), f.clone());
                Ok(Box::new(MemFile(f)))
            }
        }
    }
}

impl VfsFile for MemFile {
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        let data = self.0.lock().expect("lock");
        let start = usize::try_from(off).unwrap_or(usize::MAX);
        let end = start.saturating_add(buf.len());
        if end > data.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf.copy_from_slice(&data[start..end]);
        Ok(())
    }

    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        let mut data = self.0.lock().expect("lock");
        let start = off as usize;
        if data.len() < start + buf.len() {
            data.resize(start + buf.len(), 0);
        }
        data[start..start + buf.len()].copy_from_slice(buf);
        Ok(())
    }

    fn size(&self) -> io::Result<u64> {
        Ok(self.0.lock().expect("lock").len() as u64)
    }

    fn set_size(&self, len: u64) -> io::Result<()> {
        self.0.lock().expect("lock").resize(len as usize, 0);
        Ok(())
    }

    fn sync(&self, _mode: SyncMode) -> io::Result<()> {
        Ok(())
    }
}

/// What a `FaultVfs` does wrong, set by a test.
#[derive(Default)]
pub struct Faults {
    /// Fail every write once this many writes have succeeded.
    pub fail_writes_after: Option<u64>,
    /// Flip the lowest bit of the byte at this file offset on every read
    /// that covers it (the file itself stays intact).
    pub flip_on_read: Option<u64>,
    pub writes: u64,
    /// Crash once this many writes, size changes and syncs have been
    /// done: that one and every later one fails and changes nothing.
    /// `FaultVfs::crash_image` then gives what a disk could hold.
    pub crash_after: Option<u64>,
    pub ops: u64,
    /// Fail the sync with this number (counting from 0) the way Linux
    /// fails an fsync: the writes it covered are dropped from the disk
    /// but stay readable, and a later sync does not bring them back
    /// (fsyncgate, chapter 8).
    pub fail_sync: Option<u64>,
    pub syncs: u64,
    /// Chapter 24: fail the read with this number (counting from 0),
    /// once, as a disk does with a sector it cannot read (EIO).
    pub fail_read: Option<u64>,
    /// Chapter 24: the read with this number returns wrong bytes in the
    /// second half of the buffer and reports success: a lying read (a
    /// misdirected or corrupted transfer), which checksums must catch.
    pub lying_read: Option<u64>,
    pub reads: u64,
}

/// A change to a file that no sync has made durable yet.
enum Op {
    Write(u64, Vec<u8>),
    SetSize(u64),
}

/// One file as a disk sees it: the bytes made durable by the last sync,
/// and the changes since.
#[derive(Default)]
struct Disk {
    durable: Vec<u8>,
    pending: Vec<Op>,
    /// Created and not yet made durable by a sync of its directory: a
    /// crash may leave no file at all.
    new: bool,
}

fn apply(data: &mut Vec<u8>, op: &Op) {
    match op {
        Op::Write(off, buf) => {
            let start = *off as usize;
            if data.len() < start + buf.len() {
                data.resize(start + buf.len(), 0);
            }
            data[start..start + buf.len()].copy_from_slice(buf);
        }
        Op::SetSize(len) => data.resize(*len as usize, 0),
    }
}

/// What `crash_image` did to the writes that were not synced.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CrashCounts {
    pub kept: u64,
    pub lost: u64,
    pub torn: u64,
    /// Files created without a sync of their directory, gone.
    pub files_lost: u64,
}

/// Wraps another `Vfs` and breaks it on purpose, so tests can see what
/// the pager does with a failed write, a damaged read, or a crash that
/// loses or tears the writes no sync had made durable.
#[derive(Clone)]
pub struct FaultVfs<V> {
    inner: V,
    pub faults: Arc<Mutex<Faults>>,
    disks: Arc<Mutex<HashMap<PathBuf, Disk>>>,
}

struct FaultFile {
    inner: Box<dyn VfsFile>,
    faults: Arc<Mutex<Faults>>,
    disks: Arc<Mutex<HashMap<PathBuf, Disk>>>,
    path: PathBuf,
}

impl<V: Vfs> FaultVfs<V> {
    /// Every file already in `inner` counts as durable.
    pub fn new(inner: V) -> FaultVfs<V> {
        FaultVfs {
            inner,
            faults: Arc::default(),
            disks: Arc::default(),
        }
    }

    /// The files as a crash could leave them (the model SQLite's crash
    /// tests use): what the last sync made durable, then each later
    /// change kept, lost or, for a write, torn into a mix of new and old
    /// 512-byte sectors, chosen by `seed`. A file created since the last
    /// sync of its directory may be missing altogether.
    pub fn crash_image(&self, seed: u64) -> (MemVfs, CrashCounts) {
        let mut r = seed;
        let mut c = CrashCounts::default();
        let out = MemVfs::new();
        let disks = self.disks.lock().expect("lock");
        let mut paths: Vec<&PathBuf> = disks.keys().collect();
        paths.sort(); // the same seed gives the same image
        for path in paths {
            let d = &disks[path];
            if d.new && splitmix(&mut r).is_multiple_of(2) {
                c.files_lost += 1;
                continue;
            }
            let mut data = d.durable.clone();
            for op in &d.pending {
                match (splitmix(&mut r) % 3, op) {
                    (0, _) => c.lost += 1,
                    (1, _) | (_, Op::SetSize(_)) => {
                        apply(&mut data, op);
                        c.kept += 1;
                    }
                    (_, Op::Write(off, buf)) => {
                        // The file grows as for the whole write; each
                        // sector is new or keeps what was there.
                        let end = *off as usize + buf.len();
                        if data.len() < end {
                            data.resize(end, 0);
                        }
                        for (i, sector) in buf.chunks(512).enumerate() {
                            if splitmix(&mut r).is_multiple_of(2) {
                                let at = *off as usize + i * 512;
                                data[at..at + sector.len()]
                                    .copy_from_slice(sector);
                            }
                        }
                        c.torn += 1;
                    }
                }
            }
            let f = out.open(path, true).expect("new file");
            f.write_at(&data, 0).expect("memory");
            f.set_size(data.len() as u64).expect("memory");
        }
        (out, c)
    }
}

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl<V: Vfs> Vfs for FaultVfs<V> {
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>> {
        let inner = self.inner.open(path, create)?;
        let mut disks = self.disks.lock().expect("lock");
        if !disks.contains_key(path) {
            // A file that exists already is durable as it is.
            let mut durable = vec![0u8; inner.size()? as usize];
            inner.read_at(&mut durable, 0)?;
            let disk = Disk {
                durable,
                pending: Vec::new(),
                new: create,
            };
            disks.insert(path.to_path_buf(), disk);
        }
        Ok(Box::new(FaultFile {
            inner,
            faults: self.faults.clone(),
            disks: self.disks.clone(),
            path: path.to_path_buf(),
        }))
    }

    fn sync_dir(&self, path: &Path, mode: SyncMode) -> io::Result<()> {
        self.inner.sync_dir(path, mode)?;
        if mode == SyncMode::Off {
            return Ok(());
        }
        let dir = path.parent();
        let mut disks = self.disks.lock().expect("lock");
        for (p, d) in disks.iter_mut() {
            if p.parent() == dir {
                d.new = false;
            }
        }
        Ok(())
    }
}

impl FaultFile {
    /// Counts one write, size change or sync; fails once crashed.
    fn op(&self) -> io::Result<()> {
        let mut f = self.faults.lock().expect("lock");
        if f.crash_after.is_some_and(|n| f.ops >= n) {
            return Err(io::Error::other("injected crash"));
        }
        f.ops += 1;
        Ok(())
    }

    fn log(&self, op: Op) {
        let mut disks = self.disks.lock().expect("lock");
        let disk = disks.get_mut(&self.path).expect("opened");
        disk.pending.push(op);
    }
}

impl VfsFile for FaultFile {
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        let (fail, lie) = {
            let mut f = self.faults.lock().expect("lock");
            let n = f.reads;
            f.reads += 1;
            (f.fail_read == Some(n), f.lying_read == Some(n))
        };
        if fail {
            return Err(io::Error::other("injected read failure"));
        }
        self.inner.read_at(buf, off)?;
        if lie {
            let half = buf.len() / 2;
            buf[half..].iter_mut().for_each(|b| *b ^= 0xa5);
        }
        let at = self.faults.lock().expect("lock").flip_on_read;
        if let Some(at) = at
            && at >= off
            && at < off + buf.len() as u64
        {
            buf[(at - off) as usize] ^= 1;
        }
        Ok(())
    }

    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        {
            let mut f = self.faults.lock().expect("lock");
            if f.fail_writes_after.is_some_and(|n| f.writes >= n) {
                return Err(io::Error::other("injected write failure"));
            }
            f.writes += 1;
        }
        self.op()?;
        self.inner.write_at(buf, off)?;
        self.log(Op::Write(off, buf.to_vec()));
        Ok(())
    }

    fn size(&self) -> io::Result<u64> {
        self.inner.size()
    }

    fn set_size(&self, len: u64) -> io::Result<()> {
        self.op()?;
        self.inner.set_size(len)?;
        self.log(Op::SetSize(len));
        Ok(())
    }

    fn try_lock(&self, start: u64, len: u64, kind: Lock) -> io::Result<bool> {
        self.inner.try_lock(start, len, kind)
    }

    fn unlock(&self, start: u64, len: u64) -> io::Result<()> {
        self.inner.unlock(start, len)
    }

    fn sync(&self, mode: SyncMode) -> io::Result<()> {
        self.op()?;
        let failed = {
            let mut f = self.faults.lock().expect("lock");
            f.syncs += 1;
            f.fail_sync == Some(f.syncs - 1)
        };
        let mut disks = self.disks.lock().expect("lock");
        let disk = disks.get_mut(&self.path).expect("opened");
        if failed {
            // Linux after a failed writeback: the pages are marked clean,
            // so the data stays readable from the cache but no later
            // fsync will write it (LWN, "PostgreSQL's fsync() surprise").
            disk.pending.clear();
            return Err(io::Error::other("injected sync failure"));
        }
        self.inner.sync(mode)?;
        if mode == SyncMode::Off {
            return Ok(());
        }
        for op in std::mem::take(&mut disk.pending) {
            apply(&mut disk.durable, &op);
        }
        Ok(())
    }
}
