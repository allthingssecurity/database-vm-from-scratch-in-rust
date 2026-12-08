//! platodb in a browser (chapter 20). The crate builds the WebAssembly
//! module that a page's dedicated worker loads (`--target
//! wasm32-unknown-unknown --profile web`). It holds three things:
//!
//! - `abi`: the boundary with the worker's JavaScript, the functions the
//!   module exports and imports, and the `Vfs` that reads and writes the
//!   files the worker opened in the browser's Origin Private File System
//!   (spec 13.1.4);
//! - `shell`: the requests the worker sends, as text (`open`, `sql`,
//!   `kv`, `txn`, `check`, `close`), answered with what the command line
//!   prints for the same work;
//! - with the feature `suite`, the conformance suite (spec 14.3), run on
//!   files the page fetched.
//!
//! Nothing here waits: every call into the module runs to its end, so
//! the store's code is the same synchronous code as natively.
#![deny(unsafe_code)]

#[cfg(target_arch = "wasm32")]
mod abi;
pub mod shell;

/// The suite's files from the bytes a page sends: for each, its name, a
/// newline, its length in bytes, a newline, and its bytes.
#[cfg(feature = "suite")]
pub fn suite_files(
    b: &[u8],
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut files = std::collections::BTreeMap::new();
    let mut rest = b;
    let line = |r: &[u8]| -> Result<(String, usize), String> {
        let n = r.iter().position(|&c| c == b'\n').ok_or("no newline")?;
        Ok((String::from_utf8_lossy(&r[..n]).into_owned(), n + 1))
    };
    while !rest.is_empty() {
        let (name, a) = line(rest)?;
        let (len, b) = line(&rest[a..])?;
        let len: usize = len.parse().map_err(|_| format!("{name}: length"))?;
        let start = a + b;
        let body = rest
            .get(start..start + len)
            .ok_or_else(|| format!("{name}: cut short"))?;
        files.insert(name, String::from_utf8_lossy(body).into_owned());
        rest = &rest[start + len..];
    }
    Ok(files)
}
