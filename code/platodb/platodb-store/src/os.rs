//! `store::os`: the `Vfs` on a real file system. This is the only module
//! of platodb that may use Unix-only or Windows-only APIs, each behind
//! `cfg` with the other side implemented.

use crate::vfs::{Vfs, VfsFile};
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

    fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }
}
