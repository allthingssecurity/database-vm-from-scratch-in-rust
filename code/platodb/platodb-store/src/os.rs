//! `store::os`: the `Vfs` on a real file system. This is the only module
//! of platodb that may use Unix-only or Windows-only APIs, each behind
//! `cfg` with the other side implemented, and the only one with `unsafe`
//! (chapter 7: the byte-range locks, which std does not offer; chapter
//! 8: the macOS sync calls, which std does not offer either).
#![allow(unsafe_code)]

use crate::vfs::{Lock, SyncMode, Vfs, VfsFile};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

pub struct OsVfs;

struct OsFile {
    file: File,
    /// Targets without positioned I/O in std (wasm32-wasip2 today) seek
    /// and then read, which must not interleave.
    #[cfg(not(any(unix, windows)))]
    cursor: std::sync::Mutex<()>,
}

impl Vfs for OsVfs {
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(create)
            .open(path)?;
        Ok(Box::new(OsFile {
            file,
            #[cfg(not(any(unix, windows)))]
            cursor: std::sync::Mutex::new(()),
        }))
    }

    /// Unix: a new file's name lives in its directory, and fsync(2) on
    /// the file "does not necessarily ensure that the entry in the
    /// directory containing the file has also reached disk"; the
    /// directory needs its own sync (spec 13.1.3).
    #[cfg(unix)]
    fn sync_dir(&self, path: &Path, mode: SyncMode) -> io::Result<()> {
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        sync_file(&File::open(dir)?, mode)
    }

    // Windows and WASI: no directory sync, as in SQLite, whose Windows
    // VFS ignores its own directory-sync flag ("Not used on win32").
}

impl VfsFile for OsFile {
    #[cfg(unix)]
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        // pread(2): the offset is an argument, the file cursor stays.
        std::os::unix::fs::FileExt::read_exact_at(&self.file, buf, off)
    }

    #[cfg(unix)]
    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(&self.file, buf, off)
    }

    // Windows has seek_read and seek_write but no "exact" or "all" forms
    // in stable std, so we loop until the whole buffer is done.
    #[cfg(windows)]
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match self.file.seek_read(&mut buf[done..], off + done as u64) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match self.file.seek_write(&buf[done..], off + done as u64) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        let _g = self.cursor.lock().expect("lock");
        (&self.file).seek(SeekFrom::Start(off))?;
        (&self.file).read_exact(buf)
    }

    #[cfg(not(any(unix, windows)))]
    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        let _g = self.cursor.lock().expect("lock");
        (&self.file).seek(SeekFrom::Start(off))?;
        (&self.file).write_all(buf)
    }

    fn size(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.len())
    }

    fn set_size(&self, len: u64) -> io::Result<()> {
        self.file.set_len(len)
    }

    fn sync(&self, mode: SyncMode) -> io::Result<()> {
        sync_file(&self.file, mode)
    }

    fn try_lock(&self, start: u64, len: u64, kind: Lock) -> io::Result<bool> {
        lock_range(&self.file, start, len, Some(kind))
    }

    fn unlock(&self, start: u64, len: u64) -> io::Result<()> {
        lock_range(&self.file, start, len, None).map(|_| ())
    }
}

/// macOS: fsync(2) only hands the data to the drive, which "may not
/// physically write the data to the platters for quite some time and it
/// may be written in an out-of-order sequence" (fsync(2)). F_FULLFSYNC
/// also flushes the drive's cache; F_BARRIERFSYNC only keeps the order.
/// Rust's `sync_data` and `sync_all` are both F_FULLFSYNC on Apple
/// systems, so the other two calls are made here (spec 12.4).
#[cfg(target_vendor = "apple")]
fn sync_file(file: &File, mode: SyncMode) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    let cmd = match mode {
        SyncMode::Off => return Ok(()),
        SyncMode::Full => libc::F_FULLFSYNC,
        SyncMode::Barrier => libc::F_BARRIERFSYNC,
        SyncMode::Fsync => {
            // SAFETY: fsync takes a descriptor, which stays open while
            // `file` is borrowed, and touches no memory of ours.
            return match unsafe { libc::fsync(fd) } {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            };
        }
    };
    // SAFETY: as above; these fcntl commands take no third argument.
    if unsafe { libc::fcntl(fd, cmd) } != -1 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        // A file system without the command (a network share, FAT on
        // some versions) says so with ENOTSUP or EINVAL: then fsync, as
        // SQLite's full_fsync() does. Any other error is a failed sync.
        Some(libc::ENOTSUP | libc::EINVAL) => {
            // SAFETY: as above.
            match unsafe { libc::fsync(fd) } {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        }
        _ => Err(e),
    }
}

/// Linux and the other Unix systems: fdatasync(2) for `full` (Rust's
/// `sync_data`), which skips metadata that reading the data back does
/// not need, such as the time of the last change; fsync(2) for `fsync`.
/// Linux has no call that orders writes without waiting for them, so
/// `barrier` is `full`. Windows: FlushFileBuffers for every mode but
/// `off` (Rust's `sync_data` and `sync_all` are both that call).
#[cfg(not(target_vendor = "apple"))]
fn sync_file(file: &File, mode: SyncMode) -> io::Result<()> {
    match mode {
        SyncMode::Off => Ok(()),
        SyncMode::Full | SyncMode::Barrier => file.sync_data(),
        SyncMode::Fsync => file.sync_all(),
    }
}

/// Linux and macOS: open file description (OFD) locks, `fcntl` with
/// `F_OFD_SETLK`. Classic POSIX locks (`F_SETLK`) belong to the process,
/// so two connections in one process would not exclude each other, and
/// closing any descriptor of the file drops all of them (spec 13.1.2).
/// An OFD lock belongs to the open file, like a lock on Windows.
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
))]
fn lock_range(
    file: &File,
    start: u64,
    len: u64,
    kind: Option<Lock>,
) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let ty = match kind {
        Some(Lock::Shared) => libc::F_RDLCK,
        Some(Lock::Exclusive) => libc::F_WRLCK,
        None => libc::F_UNLCK,
    };
    // SAFETY: `flock` is a plain C struct of integers, for which all
    // zeros is a valid value; OFD locks require `l_pid` to be 0.
    let mut fl: libc::flock = unsafe { std::mem::zeroed() };
    fl.l_type = ty as libc::c_short;
    fl.l_whence = libc::SEEK_SET as libc::c_short;
    fl.l_start = start as libc::off_t;
    fl.l_len = len as libc::off_t;
    // SAFETY: the descriptor stays open while `file` is borrowed, and
    // `fl` is a valid `flock` that outlives the call, which only reads
    // it (F_OFD_SETLK does not write the struct back).
    let r = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &fl) };
    if r == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        // fcntl(2): "If a conflicting lock is held by another process,
        // this call returns -1 and sets errno to EACCES or EAGAIN".
        Some(libc::EACCES | libc::EAGAIN) if kind.is_some() => Ok(false),
        _ => Err(e),
    }
}

/// Windows: `LockFileEx` with `LOCKFILE_FAIL_IMMEDIATELY`. Its locks
/// belong to the handle and are mandatory: a locked byte cannot be read
/// or written through another handle, which is why the lock region lies
/// beyond the largest possible database (spec 4.7). std's `File::lock`
/// locks the whole file this way and would block every other reader.
#[cfg(windows)]
fn lock_range(
    file: &File,
    start: u64,
    len: u64,
    kind: Option<Lock>,
) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
        UnlockFileEx,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;
    // SAFETY: OVERLAPPED is a plain C struct; all zeros is valid (no
    // event, offset 0 until we set it).
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.Anonymous.Anonymous.Offset = start as u32;
    ov.Anonymous.Anonymous.OffsetHigh = (start >> 32) as u32;
    let (lo, hi) = (len as u32, (len >> 32) as u32);
    let h = file.as_raw_handle();
    let ok = match kind {
        Some(k) => {
            let mut flags = LOCKFILE_FAIL_IMMEDIATELY;
            if k == Lock::Exclusive {
                flags |= LOCKFILE_EXCLUSIVE_LOCK;
            }
            // SAFETY: the handle is open while `file` is borrowed; the
            // file was opened without FILE_FLAG_OVERLAPPED, so the call
            // completes before it returns and `ov` outlives it.
            unsafe { LockFileEx(h, flags, 0, lo, hi, &mut ov) }
        }
        // SAFETY: as above.
        None => unsafe { UnlockFileEx(h, 0, lo, hi, &mut ov) },
    };
    if ok != 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(c) if c == ERROR_LOCK_VIOLATION as i32 && kind.is_some() => {
            Ok(false)
        }
        _ => Err(e),
    }
}

/// Elsewhere (wasm32-wasip2 today, which has no file locks): no locks,
/// so one connection per file. In the browser, chapter 20 lets one
/// worker own the file and elects it with Web Locks.
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
fn lock_range(
    _file: &File,
    _start: u64,
    _len: u64,
    _kind: Option<Lock>,
) -> io::Result<bool> {
    Ok(true)
}
