//! Chapter 24: what each fuzz target checks, on any input. The fuzzer
//! (`fuzz/`, cargo-fuzz with libFuzzer, nightly) calls these with the
//! bytes it makes up; `tests/fuzzed.rs` calls them on stable with every
//! input kept in `fuzz/regress/`, so a bug the fuzzer found stays found.
//!
//! The rule for all of them (spec 3.4, 4.4, 6.7): untrusted
//! bytes give a value or an error, never a panic. An `Err` here is a
//! broken promise that is not a panic: a decoder that accepts bytes it
//! would not write, a program the verifier passed that then runs
//! differently, an index that no longer matches its table.

use crate::verdicts::judge_one;
use platodb::{Database, Fixed, Options, Source};
use platodb_format::header::Header;
use platodb_format::page::{self, PageHeader};
use platodb_format::wal::{FrameHeader, WalHeader};
use platodb_format::{PAGE_SIZE, chunk, json, key, literal, row};
use platodb_store::{MemVfs, Vfs, wal_path};
use platodb_vm::{Program, assemble, disassemble};
use std::path::Path;

/// Keys, rows, documents, column chunks, headers, pages, WAL headers
/// and frames, literals. A key, row or document the decoder accepts
/// must be the exact bytes the encoder writes for its value: decoders
/// refuse every other spelling (spec 3.1, 3.2, 3.3).
pub fn format(data: &[u8]) -> Result<(), String> {
    if let Ok(parts) = key::decode(data)
        && key::encode_dir(&parts) != data
    {
        return Err(format!(
            "key {:02x?} decodes to {parts:?}, \
                            which encodes otherwise",
            data
        ));
    }
    if let Ok(vals) = row::decode(data)
        && row::encode(&vals) != data
    {
        return Err(format!(
            "row {:02x?} decodes to {vals:?}, \
                            which encodes otherwise",
            data
        ));
    }
    // `json::decode` reads what `validate` passed (spec 3.3).
    if json::validate(data).is_ok() {
        let j = json::decode(data).map_err(|e| format!("valid, then {e}"))?;
        if json::encode(&j) != data {
            return Err(format!("document {data:02x?} re-encodes otherwise"));
        }
        json::to_text(data).map_err(|e| format!("valid, not text: {e}"))?;
    }
    if let Ok(c) = chunk::decode(data) {
        let _ = c.data.values();
    }
    let _ = Header::decode(data);
    let _ = PageHeader::read(data, 1);
    if data.len() == PAGE_SIZE {
        let _ = page::verify(data, 1);
    }
    let _ = WalHeader::decode(data);
    let _ = FrameHeader::decode(data);
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = literal::parse_value(s);
        let _ = literal::parse_key_part(s);
        let _ = json::parse(s);
    }
    Ok(())
}

/// A program file: loaded, then judged as chapter 11's `--verdicts`
/// judges a damaged program (run without the verifier; if it verifies,
/// run with it, the same rows, error and steps, within the bound); and
/// what loads must disassemble and assemble back to the same bytes
/// (spec 7.5).
pub fn program(data: &[u8]) -> Result<(), String> {
    let Ok(p) = Program::decode(data) else {
        return Ok(());
    };
    judge_one(&p)?;
    let text = disassemble(&p);
    let again = assemble(&text).map_err(|e| {
        format!("its disassembly does not assemble: {e}\n{text}")
    })?;
    if again.encode() != p.encode() {
        return Err(format!(
            "disassembled and assembled, other bytes:\n{text}"
        ));
    }
    Ok(())
}

/// Assembly text: what assembles must disassemble and assemble to the
/// same program (spec 7.5), and then be judged like a loaded one.
pub fn asm(data: &[u8]) -> Result<(), String> {
    let Ok(src) = std::str::from_utf8(data) else {
        return Ok(());
    };
    let Ok(p) = assemble(src) else {
        return Ok(());
    };
    let text = disassemble(&p);
    let again = assemble(&text).map_err(|e| {
        format!("its disassembly does not assemble: {e}\n{text}")
    })?;
    if again.encode() != p.encode() {
        return Err(format!(
            "disassembled and assembled, other bytes:\n{text}"
        ));
    }
    let back = Program::decode(&p.encode())
        .map_err(|e| format!("its own encoding does not load: {e}"))?;
    judge_one(&back)
}

/// A database file and its WAL: two bytes give the file's length in
/// pages, the file follows, the rest is the WAL. Every page and frame
/// gets a correct checksum first (a page's CRC32C, the WAL's chain), as
/// someone who crafts a file would make them: random bytes alone would
/// almost never get past the checksums to the code behind them. Then
/// `platodb check`: recovery, every page, every index.
pub fn file(data: &[u8]) -> Result<(), String> {
    if data.len() < 2 {
        return Ok(());
    }
    let pages = u16::from_le_bytes([data[0], data[1]]) as usize % 64;
    let rest = &data[2..];
    let cut = (pages * PAGE_SIZE).min(rest.len());
    let mut db = rest[..cut].to_vec();
    let mut wal = rest[cut..].to_vec();
    seal(&mut db, &mut wal);
    let vfs = MemVfs::new();
    let path = Path::new("fuzz.db");
    let f = vfs.open(path, true).map_err(|e| e.to_string())?;
    f.write_at(&db, 0).map_err(|e| e.to_string())?;
    if !wal.is_empty() {
        let w = vfs.open(&wal_path(path), true).map_err(|e| e.to_string())?;
        w.write_at(&wal, 0).map_err(|e| e.to_string())?;
    }
    let host = Box::new(Fixed {
        fuel: 1_000_000,
        ..crate::HOST
    });
    let _ = platodb::script::check(
        &vfs,
        path,
        "fuzz.db",
        Options::default(),
        host,
        &mut |_| {},
    );
    Ok(())
}

/// Correct checksums on every whole page of `db` and every frame of
/// `wal` whose header decodes.
pub fn seal(db: &mut [u8], wal: &mut [u8]) {
    for (n, p) in db.as_chunks_mut::<PAGE_SIZE>().0.iter_mut().enumerate() {
        seal_page(p, n as u32);
    }
    let hl = platodb_format::wal::WAL_HEADER_LEN;
    let Ok(h) = WalHeader::decode(wal) else {
        return;
    };
    let head = h.encode();
    wal[..hl].copy_from_slice(&head);
    let mut prev = h.crc();
    let fl = platodb_format::wal::FRAME_HEADER_LEN;
    let mut at = hl;
    while at + fl + PAGE_SIZE <= wal.len() {
        let Ok(fh) = FrameHeader::decode(&wal[at..at + fl]) else {
            break;
        };
        let mut pg = wal[at + fl..at + fl + PAGE_SIZE].to_vec();
        seal_page(&mut pg, fh.pgno);
        let end = at + platodb_format::wal::FRAME_LEN;
        prev = fh.encode(prev, &pg, &mut wal[at..end]);
        at += fl + PAGE_SIZE;
    }
}

/// A page's checksum: page 0 keeps it at byte 60, after the file
/// header's fields (spec 4.2); every other page in its first four bytes.
fn seal_page(p: &mut [u8], pgno: u32) {
    if pgno == 0 {
        let at = platodb_format::header::HEADER_CRC_AT;
        let c = page::page_crc(p, at, 0);
        p[at..at + 4].copy_from_slice(&c.to_le_bytes());
    } else {
        page::seal(p, pgno);
    }
}

/// SQL text, run statement by statement on a small database of three
/// tables, with fuel for 100,000 instructions a statement. Afterwards
/// every index must still match its table (spec 5.3).
pub fn sql(data: &[u8]) -> Result<(), String> {
    let Ok(src) = std::str::from_utf8(data) else {
        return Ok(());
    };
    let vfs = MemVfs::new();
    let host = Box::new(crate::SuiteHost(Fixed {
        fuel: 100_000,
        ..crate::HOST
    }));
    let db = Database::open_with(
        &vfs,
        Path::new("fuzz.db"),
        Options::default(),
        host,
    )
    .map_err(|e| e.to_string())?;
    for s in SCHEMA.iter().copied().chain(src.split(';')) {
        let Ok(mut st) = db.prepare(Source::sql(s)) else {
            continue;
        };
        while let Ok(true) = st.step() {}
    }
    let bad: Vec<String> = db
        .check_indexes()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(l, _)| l)
        .collect();
    if !bad.is_empty() {
        return Err(format!("indexes no longer match: {bad:?}"));
    }
    Ok(())
}

/// The tables the SQL target starts from: every type, a composite key,
/// a rowid table, indexes, NULLs.
pub const SCHEMA: &[&str] = &[
    "CREATE TABLE t (id int PRIMARY KEY, a int, b float, c text, d bool)",
    "CREATE TABLE u (k text, n int, x float, PRIMARY KEY (k, n))",
    "CREATE TABLE r (a int, b text)",
    "CREATE INDEX t_a ON t (a)",
    "CREATE INDEX t_cb ON t (c, b)",
    "CREATE INDEX u_x ON u (x)",
    "INSERT INTO t VALUES (1, 2, 1.5, 'x', true), (2, NULL, -0.0, NULL, \
     false), (3, -7, 2.5, 'ab', NULL)",
    "INSERT INTO u VALUES ('a', 1, 0.5), ('a', 2, NULL), ('b', 1, -3.0)",
    "INSERT INTO r VALUES (1, 'p'), (NULL, NULL), (1, 'p')",
];
