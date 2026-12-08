//! Chapter 21: a database leaves its home as one file (spec 4.12), from
//! the command line and the C ABI as from the browser.
//!
//! `export` writes the pages a reader sees, through the pager, inside one
//! read transaction: a snapshot, consistent while other connections keep
//! writing, with the WAL's committed frames in place. It is the file a
//! checkpoint would leave, without the checkpoint. `import` checks the
//! file first (magic, checksum, versions, length), then replaces the
//! database's bytes and empties its WAL, as chapter 20's worker does.

use crate::{Error, Result};
use platodb_format::PAGE_SIZE;
use platodb_format::header::Header;
use platodb_store::{OsVfs, Pager, StoreError, Vfs, wal_path};
use std::path::Path;

/// What an export or an import did, for the command line to print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Copied {
    pub pages: u32,
    pub bytes: u64,
}

/// Writes the database at `path` to `out`, a new file: page 0 holds the
/// snapshot's header, pages 1 and up each page as the snapshot sees it.
pub fn export(path: &Path, out: &Path, opts: crate::Options) -> Result<Copied> {
    let sync = opts.sync;
    let pager = Pager::open(&OsVfs, path, opts)?;
    pager.begin()?;
    let header = pager.header();
    let file = OsVfs
        .open(out, true)
        .map_err(|e| Error::Usage(format!("{}: {e}", out.display())))?;
    let copy = || -> std::result::Result<u64, StoreError> {
        file.write_at(&header.encode(), 0)?;
        for pgno in 1..header.page_count {
            let page = pager.get_once(pgno)?;
            file.write_at(&page[..], pgno as u64 * PAGE_SIZE as u64)?;
        }
        file.sync(sync)?;
        Ok(file.size()?)
    };
    let bytes = copy()?;
    pager.close()?;
    Ok(Copied {
        pages: header.page_count,
        bytes,
    })
}

/// Replaces the database at `path` with the file `from` (spec 4.12):
/// nothing is touched unless `from` is a platodb file this platodb can
/// read whole. No connection may have `path` open meanwhile.
pub fn import(
    path: &Path,
    from: &Path,
    opts: crate::Options,
) -> Result<Copied> {
    let bytes = std::fs::read(from)
        .map_err(|e| Error::Usage(format!("{}: {e}", from.display())))?;
    let (header, _) = Header::decode(&bytes[..bytes.len().min(PAGE_SIZE)])
        .map_err(|e| Error::Usage(format!("{}: {e}", from.display())))?;
    let want = header.page_count as u64 * PAGE_SIZE as u64;
    if bytes.len() as u64 != want {
        return Err(Error::Usage(format!(
            "{}: {} bytes, but its header says {} pages ({want} bytes)",
            from.display(),
            bytes.len(),
            header.page_count
        )));
    }
    // `open` with `create` makes a new file and refuses an old one.
    let open = |p: &Path| OsVfs.open(p, !p.exists());
    let replace = || -> std::io::Result<()> {
        let file = open(path)?;
        file.set_size(0)?;
        file.write_at(&bytes, 0)?;
        file.sync(opts.sync)?;
        let wal = open(&wal_path(path))?;
        wal.set_size(0)?;
        wal.sync(opts.sync)?;
        OsVfs.sync_dir(path, opts.sync)
    };
    replace().map_err(StoreError::from)?;
    Ok(Copied {
        pages: header.page_count,
        bytes: want,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("platodb-files-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn answers(path: &Path) -> Vec<String> {
        let db = Database::open(path).unwrap();
        let mut rows = Vec::new();
        db.exec(crate::Source::sql("SELECT * FROM t"), &[], |r| {
            rows.push(format!("{r:?}"))
        })
        .unwrap();
        db.close().unwrap();
        rows
    }

    #[test]
    fn export_is_the_checkpointed_file() {
        let dir = scratch("export");
        let (a, b) = (dir.join("a.db"), dir.join("b.db"));
        let db = Database::open(&a).unwrap();
        let sql = |s: &str| db.exec(crate::Source::sql(s), &[], |_| {});
        sql("CREATE TABLE t (id int, s text, PRIMARY KEY (id))").unwrap();
        for i in 0..300 {
            sql(&format!("INSERT INTO t VALUES ({i}, 'row {i}')")).unwrap();
        }
        // The connection is still open: the last commits are in the WAL.
        let out = dir.join("out.db");
        let opts = crate::Options::default();
        let c = export(&a, &out, opts).unwrap();
        assert_eq!(c.bytes, c.pages as u64 * PAGE_SIZE as u64);
        db.close().unwrap();
        // The file `close` checkpointed is the export, byte for byte.
        assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&out).unwrap());
        import(&b, &out, opts).unwrap();
        assert_eq!(answers(&b), answers(&a));
        assert_eq!(std::fs::metadata(wal_path(&b)).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_refuses_what_it_cannot_read() {
        let dir = scratch("import");
        let (db, bad) = (dir.join("db.db"), dir.join("bad.db"));
        std::fs::write(&bad, b"SQLite format 3\0 and more").unwrap();
        let e = import(&db, &bad, crate::Options::default()).unwrap_err();
        assert!(e.to_string().contains("not a platodb database file"));
        assert!(!db.exists(), "nothing written");
        let mut h = Header::new();
        h.read_version = 2;
        std::fs::write(&bad, h.encode()).unwrap();
        let e = import(&db, &bad, crate::Options::default()).unwrap_err();
        assert!(e.to_string().contains("file needs read version 2"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
