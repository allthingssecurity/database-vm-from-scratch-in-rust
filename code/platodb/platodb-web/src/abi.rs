//! The boundary between platodb's WebAssembly module and the JavaScript
//! of the worker that runs it: the only module of this crate with
//! `unsafe` code.
//!
//! WebAssembly passes numbers across, nothing else. So a request travels
//! through one buffer in the module's memory: the worker asks for room
//! (`pdb_buffer`), copies the request's UTF-8 bytes there, and calls
//! `pdb_request`, which leaves the answer in the same buffer. Going the
//! other way, platodb calls the worker's functions (the imports, module
//! `platodb`) with a file number, a pointer into its memory, a length
//! and an offset; the worker reads or writes the bytes there with the
//! file's synchronous access handle. wasm-bindgen generates code of this
//! kind; here it is written out, about 200 lines in all.
#![allow(unsafe_code)]

use crate::shell::Shell;
use platodb::Host;
use platodb_store::{SyncMode, Vfs, VfsFile};
use std::cell::RefCell;
use std::io;
use std::path::Path;

#[link(wasm_import_module = "platodb")]
unsafe extern "C" {
    /// The number of the file `name` (UTF-8 at `ptr`, `len` bytes) that
    /// the worker opened before the database, or -1.
    fn file_open(ptr: u32, len: u32) -> i32;
    /// Fill `len` bytes at `ptr` from offset `at` of the file: 0, or -1
    /// if the worker's call failed or read fewer bytes.
    fn file_read(file: i32, ptr: u32, len: u32, at: f64) -> i32;
    /// Write `len` bytes from `ptr` at offset `at`: 0 or -1.
    fn file_write(file: i32, ptr: u32, len: u32, at: f64) -> i32;
    /// The file's size in bytes, or -1.
    fn file_size(file: i32) -> f64;
    /// Cut or extend the file to `len` bytes: 0 or -1.
    fn file_truncate(file: i32, len: f64) -> i32;
    /// `flush()` on the file's handle: 0 or -1.
    fn file_flush(file: i32) -> i32;
    /// Copy the message of the worker's last failed call to `ptr`, at
    /// most `cap` bytes; returns the bytes copied.
    fn last_error(ptr: u32, cap: u32) -> u32;
    /// Microseconds since 1970 by the browser's clock.
    fn host_now() -> f64;
    /// 32 random bits from `crypto.getRandomValues`.
    fn host_random() -> u32;
    /// Print `len` bytes of UTF-8 at `ptr` on the browser's console.
    fn host_log(ptr: u32, len: u32);
}

/// A pointer into this module's memory, as the worker sees it: an offset
/// in a 32-bit memory.
fn addr<T>(p: *const T) -> u32 {
    p as usize as u32
}

/// The message of the worker's last failed call.
fn worker_error(what: &str) -> io::Error {
    let mut buf = vec![0u8; 256];
    // SAFETY: `buf` is ours and 256 bytes long; the worker writes at
    // most `cap` bytes from its start.
    let n = unsafe { last_error(addr(buf.as_mut_ptr()), 256) } as usize;
    let msg = String::from_utf8_lossy(&buf[..n.min(256)]).into_owned();
    io::Error::other(format!("{what}: {msg}"))
}

fn log(s: &str) {
    // SAFETY: the worker only reads `len` bytes from `ptr`, which `s`
    // holds for the length of the call.
    unsafe { host_log(addr(s.as_ptr()), s.len() as u32) }
}

/// The files of the browser: the ones the worker opened. A file that is
/// there but empty does not exist yet, as far as platodb is concerned:
/// the worker creates every file before the database opens, because
/// creating one is asynchronous and platodb's calls are not.
pub struct BrowserVfs;

struct BrowserFile(i32);

impl Vfs for BrowserVfs {
    fn open(&self, path: &Path, create: bool) -> io::Result<Box<dyn VfsFile>> {
        let name = path.to_string_lossy();
        // SAFETY: the worker only reads `len` bytes from `ptr`.
        let id = unsafe { file_open(addr(name.as_ptr()), name.len() as u32) };
        if id < 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{name}: the worker has no handle for this file"),
            ));
        }
        let f = BrowserFile(id);
        match (f.size()? > 0, create) {
            (true, true) => Err(io::ErrorKind::AlreadyExists.into()),
            (false, false) => Err(io::ErrorKind::NotFound.into()),
            _ => Ok(Box::new(f)),
        }
    }
}

impl VfsFile for BrowserFile {
    fn read_at(&self, buf: &mut [u8], off: u64) -> io::Result<()> {
        let (p, n) = (addr(buf.as_mut_ptr()), buf.len() as u32);
        // SAFETY: `buf` is borrowed mutably for the call, and the worker
        // writes at most `n` bytes from `p`, its start.
        match unsafe { file_read(self.0, p, n, off as f64) } {
            0 => Ok(()),
            _ => Err(worker_error("read")),
        }
    }

    fn write_at(&self, buf: &[u8], off: u64) -> io::Result<()> {
        let (p, n) = (addr(buf.as_ptr()), buf.len() as u32);
        // SAFETY: the worker only reads `n` bytes from `p`.
        match unsafe { file_write(self.0, p, n, off as f64) } {
            0 => Ok(()),
            _ => Err(worker_error("write")),
        }
    }

    fn size(&self) -> io::Result<u64> {
        // SAFETY: no memory crosses; any file number is safe to pass.
        let n = unsafe { file_size(self.0) };
        if n < 0.0 {
            return Err(worker_error("size"));
        }
        Ok(n as u64)
    }

    fn set_size(&self, len: u64) -> io::Result<()> {
        // SAFETY: no memory crosses.
        match unsafe { file_truncate(self.0, len as f64) } {
            0 => Ok(()),
            _ => Err(worker_error("truncate")),
        }
    }

    /// Every mode but `off` is the handle's `flush()` (spec 12.4): a
    /// page cannot ask the browser for more than that.
    fn sync(&self, mode: SyncMode) -> io::Result<()> {
        if mode == SyncMode::Off {
            return Ok(());
        }
        // SAFETY: no memory crosses.
        match unsafe { file_flush(self.0) } {
            0 => Ok(()),
            _ => Err(worker_error("flush")),
        }
    }
    // No byte-range locks: one worker owns the files, and the handles
    // themselves keep every other worker out (spec 12.5).
}

/// The host of a database in the browser (spec 13.2): the browser's
/// clock and randomness, unless `open` fixed them, and the command
/// line's fuel.
struct BrowserHost {
    now: Option<i64>,
    seed: Option<u64>,
}

impl Host for BrowserHost {
    fn now(&mut self) -> i64 {
        // SAFETY: no memory crosses.
        self.now.unwrap_or_else(|| unsafe { host_now() } as i64)
    }

    fn seed(&mut self) -> u64 {
        // SAFETY: no memory crosses.
        let r = || unsafe { host_random() } as u64;
        self.seed.unwrap_or_else(|| (r() << 32) | r())
    }

    fn fuel(&mut self) -> u64 {
        100_000_000
    }
}

thread_local! {
    /// The buffer requests and answers cross in.
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

/// Room for `len` bytes in the buffer; returns where it starts. The
/// worker copies a request there before `pdb_request`.
#[unsafe(no_mangle)]
pub extern "C" fn pdb_buffer(len: u32) -> u32 {
    BUFFER.with_borrow_mut(|b| {
        b.resize(len as usize, 0);
        addr(b.as_ptr())
    })
}

/// Runs the request in the first `len` bytes of the buffer and puts the
/// answer there; returns its length. The worker then calls `pdb_buffer`
/// with that length, which changes nothing but returns the address.
#[unsafe(no_mangle)]
pub extern "C" fn pdb_request(len: u32) -> u32 {
    std::panic::set_hook(Box::new(|p| log(&format!("platodb: {p}"))));
    let req = BUFFER.with_borrow(|b| {
        String::from_utf8_lossy(&b[..(len as usize).min(b.len())]).into_owned()
    });
    let answer = SHELL.with_borrow_mut(|s| {
        s.get_or_insert_with(|| {
            Shell::new(
                Box::new(BrowserVfs),
                Box::new(|now, seed| Box::new(BrowserHost { now, seed })),
            )
        })
        .request(&req)
        .text()
    });
    BUFFER.with_borrow_mut(|b| {
        *b = answer.into_bytes();
        b.len() as u32
    })
}

/// Chapter 10's suite, run on the files in the buffer: for each file
/// its name, a newline, its length in bytes, a newline, and its bytes.
/// The answer is the summary `platodb-conformance` prints, a line
/// `--`, and the transcript.
#[cfg(feature = "suite")]
#[unsafe(no_mangle)]
pub extern "C" fn pdb_suite(len: u32) -> u32 {
    std::panic::set_hook(Box::new(|p| log(&format!("platodb: {p}"))));
    let text =
        BUFFER.with_borrow(|b| b[..(len as usize).min(b.len())].to_vec());
    let answer = match crate::suite_files(&text) {
        Ok(files) => match platodb_conformance::run_suite_in(&files) {
            Ok(r) => format!(
                "{}--\n{}",
                platodb_conformance::summary(
                    &r,
                    &platodb_conformance::build_name()
                ),
                r.transcript
            ),
            Err(e) => format!("platodb-conformance: {e}\n--\n"),
        },
        Err(e) => format!("platodb-conformance: {e}\n--\n"),
    };
    BUFFER.with_borrow_mut(|b| {
        *b = answer.into_bytes();
        b.len() as u32
    })
}
