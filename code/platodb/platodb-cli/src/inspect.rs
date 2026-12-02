//! `platodb init` writes a new database file; `platodb inspect` prints
//! its header (spec 4.2). Chapter 4 moves file access behind the pager.

use platodb_format::PAGE_SIZE;
use platodb_format::header::{Access, Header};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

/// A new database is one page: page 0, the header.
pub fn init(path: &str) -> Result<(), String> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true) // never overwrite an existing file
        .open(path)
        .map_err(|e| format!("{path}: {e}"))?;
    f.write_all(&Header::new().encode())
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("{path}: {e}"))?;
    println!("created {path}: 1 page of {PAGE_SIZE} bytes");
    Ok(())
}

pub fn inspect(path: &str) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{path}: {e}");
    let mut f = File::open(path).map_err(err)?;
    let size = f.metadata().map_err(err)?.len();
    let mut page0 = Vec::with_capacity(PAGE_SIZE);
    Read::by_ref(&mut f)
        .take(PAGE_SIZE as u64)
        .read_to_end(&mut page0)
        .map_err(err)?;
    let (h, access) =
        Header::decode(&page0).map_err(|e| format!("{path}: {e}"))?;
    let crc = u32::from_le_bytes(page0[60..64].try_into().unwrap());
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
    if access == Access::ReadOnly {
        println!("(written by a newer platodb: read-only for this one)");
    }
    let want = h.page_count as u64 * PAGE_SIZE as u64;
    if size != want {
        println!("warning: page count says {want} bytes, file has {size}");
    }
    Ok(())
}
