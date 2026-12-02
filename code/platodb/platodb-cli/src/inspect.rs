//! `platodb init` writes a new database file; `platodb inspect` prints
//! its header (spec 4.2). Both go through the pager (chapter 4).

use platodb_format::PAGE_SIZE;
use platodb_format::header::{HEADER_CRC_AT, Header};
use platodb_store::{OsVfs, Pager};
use std::path::Path;

/// How the CLI opens a database: the default pool, and the pager's trace
/// when the PLATODB_TRACE variable names it.
pub fn options() -> platodb_store::Options {
    let trace = std::env::var("PLATODB_TRACE")
        .is_ok_and(|v| v.split(',').any(|t| t == "pager"));
    platodb_store::Options {
        trace,
        ..Default::default()
    }
}

pub fn open(path: &str) -> Result<Pager, String> {
    Pager::open(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: {e}"))
}

/// A new database is one page: page 0, the header.
pub fn init(path: &str) -> Result<(), String> {
    Pager::create(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: {e}"))?;
    println!("created {path}: 1 page of {PAGE_SIZE} bytes");
    Ok(())
}

pub fn inspect(path: &str) -> Result<(), String> {
    let pager = open(path)?;
    let size = pager.file_size().map_err(|e| e.to_string())?;
    let h: Header = pager.header();
    let page0 = h.encode();
    let at = HEADER_CRC_AT;
    let crc = u32::from_le_bytes(page0[at..at + 4].try_into().unwrap());
    let w = h.writer_version;
    let rows: Vec<(&str, String)> = vec![
        ("file", format!("{path}, {size} bytes")),
        ("magic", "platodb format 1".to_string()),
        ("page size", h.page_size.to_string()),
        ("read version", h.read_version.to_string()),
        ("write version", h.write_version.to_string()),
        ("change counter", h.change_counter.to_string()),
        ("page count", h.page_count.to_string()),
        (
            "free list",
            format!("head {}, {} pages", h.freelist_head, h.freelist_count),
        ),
        ("catalog root", h.catalog_root.to_string()),
        ("kv root", h.kv_root.to_string()),
        ("application id", h.application_id.to_string()),
        ("user version", h.user_version.to_string()),
        (
            "writer version",
            format!(
                "{w} (platodb {}.{}.{})",
                w / 1_000_000,
                w / 1000 % 1000,
                w % 1000
            ),
        ),
        ("header crc32c", format!("0x{crc:08x} ok")),
    ];
    for (k, v) in rows {
        println!("{k:<16}{v}");
    }
    if h.write_version > platodb_format::header::WRITE_VERSION {
        println!("(written by a newer platodb: read-only for this one)");
    }
    let want = h.page_count as u64 * PAGE_SIZE as u64;
    if size != want {
        println!("warning: page count says {want} bytes, file has {size}");
    }
    Ok(())
}
