//! `platodb init` writes a new database file; `platodb inspect` prints
//! its header (spec 4.2) and its WAL (spec 4.8). Both go through the
//! pager (chapter 4), which recovers from the WAL on open (chapter 6).

use platodb_format::PAGE_SIZE;
use platodb_format::header::{HEADER_CRC_AT, Header};
use platodb_store::{OsVfs, Pager, SyncMode};
use std::path::Path;

/// How the CLI opens a database: the default pool, and the traces the
/// PLATODB_TRACE variable names (`pager`, `wal`, `txn`), and the sync
/// mode PLATODB_SYNC names (chapter 8).
pub fn options() -> platodb_store::Options {
    let on = |name: &str| {
        std::env::var("PLATODB_TRACE")
            .is_ok_and(|v| v.split(',').any(|t| t == name))
    };
    platodb_store::Options {
        trace: on("pager"),
        trace_wal: on("wal"),
        trace_txn: on("txn"),
        sync: sync_mode(),
        ..Default::default()
    }
}

/// PLATODB_SYNC=full|barrier|fsync|off (spec 12.4), `full` if unset. A
/// value we do not know falls back to `full`, with a warning: a typo
/// must never make a database less durable than asked.
pub fn sync_mode() -> SyncMode {
    let Ok(v) = std::env::var("PLATODB_SYNC") else {
        return SyncMode::Full;
    };
    SyncMode::parse(&v).unwrap_or_else(|| {
        eprintln!(
            "platodb: PLATODB_SYNC={v} is not full, barrier, fsync or off; \
             using full"
        );
        SyncMode::Full
    })
}

pub fn open(path: &str) -> Result<Pager, String> {
    Pager::open(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: {e}"))
}

/// A new database is one page: page 0, the header.
pub fn init(path: &str) -> Result<(), String> {
    Pager::create(&OsVfs, Path::new(path), options())
        .and_then(Pager::close)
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
        ("wal", wal_line(&pager)),
    ];
    for (k, v) in rows {
        println!("{k:<16}{v}");
    }
    if h.write_version > platodb_format::header::WRITE_VERSION {
        println!("(written by a newer platodb: read-only for this one)");
    }
    let want = h.page_count as u64 * PAGE_SIZE as u64;
    let (_, _, committed) = pager.wal_state();
    if size != want && committed == 0 {
        println!("warning: page count says {want} bytes, file has {size}");
    }
    Ok(())
}

/// One line about the WAL: its frames and what the scan at open found.
pub fn wal_line(pager: &Pager) -> String {
    let (h, frames, _) = pager.wal_state();
    let r = pager.recovery();
    if frames == 0 {
        return format!("empty (seq {}, scan stopped: {})", h.seq, r.stop);
    }
    format!(
        "{} committed by {}, seq {} (scan stopped: {})",
        crate::kv::count(frames as u64, "frame"),
        crate::kv::count(r.commits as u64, "commit"),
        h.seq,
        r.stop
    )
}
