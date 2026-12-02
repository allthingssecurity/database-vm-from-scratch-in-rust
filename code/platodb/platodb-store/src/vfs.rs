//! The `Vfs`: everything platodb asks of a file system (spec 13.1). The
//! pager only ever reads and writes whole pages at an offset, asks for the
//! size, changes the size and asks for durability. That is small enough
//! to implement on a POSIX file, a Windows file, a block of memory and,
//! in chapter 20, the browser's OPFS.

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
    /// Makes what was written durable. Chapter 8 says what that means on
    /// each platform; until then it is `File::sync_data`.
    fn sync(&self) -> io::Result<()>;
}

pub trait Vfs {
    /// Opens a file; with `create`, makes a new one and fails if it
    /// exists.
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>>;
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

    fn sync(&self) -> io::Result<()> {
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
}

/// Wraps another `Vfs` and breaks it on purpose, so tests can see what
/// the pager does with a failed write or a damaged read.
#[derive(Clone)]
pub struct FaultVfs<V> {
    inner: V,
    pub faults: Arc<Mutex<Faults>>,
}

struct FaultFile {
    inner: Box<dyn VfsFile>,
    faults: Arc<Mutex<Faults>>,
}

impl<V: Vfs> FaultVfs<V> {
    pub fn new(inner: V) -> FaultVfs<V> {
        FaultVfs {
            inner,
            faults: Arc::default(),
        }
    }
}

impl<V: Vfs> Vfs for FaultVfs<V> {
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>> {
        Ok(Box::new(FaultFile {
            inner: self.inner.open(path, create)?,
            faults: self.faults.clone(),
        }))
    }
}

impl VfsFile for FaultFile {
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        self.inner.read_at(buf, off)?;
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
        let mut f = self.faults.lock().expect("lock");
        if f.fail_writes_after.is_some_and(|n| f.writes >= n) {
            return Err(io::Error::other("injected write failure"));
        }
        f.writes += 1;
        self.inner.write_at(buf, off)
    }

    fn size(&self) -> io::Result<u64> {
        self.inner.size()
    }

    fn set_size(&self, len: u64) -> io::Result<()> {
        self.inner.set_size(len)
    }

    fn sync(&self) -> io::Result<()> {
        self.inner.sync()
    }
}
