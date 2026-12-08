//! Chapter 24: the first inputs (the seed corpus) of each fuzz target,
//! made from the conformance suite: the bytes of every key and row
//! vector, every program assembled and encoded, its text, every SQL
//! statement, and two small database files (one with its WAL). The
//! fuzzer starts from these and mutates them.
//!
//! `cargo run --release -p platodb-conformance --example seeds DIR`
//! writes DIR/format, DIR/program, DIR/asm, DIR/sql and DIR/file. The
//! suite is the one next to this crate (`code/platodb/conformance`).
use platodb::{Database, Options, Source};
use platodb_conformance::programs;
use platodb_format::literal::parse_hex;
use platodb_store::{MemVfs, Vfs, wal_path};
use std::fs;
use std::path::{Path, PathBuf};

fn put(dir: &Path, sub: &str, n: &mut usize, bytes: &[u8]) {
    let d = dir.join(sub);
    fs::create_dir_all(&d).expect("folder");
    fs::write(d.join(format!("seed-{n:04}")), bytes).expect("write");
    *n += 1;
}

fn read(vfs: &MemVfs, p: &Path) -> Vec<u8> {
    match vfs.open(p, false) {
        Ok(f) => {
            let mut b = vec![0; f.size().expect("size") as usize];
            f.read_at(&mut b, 0).expect("read");
            b
        }
        Err(_) => Vec::new(),
    }
}

/// A file target input: the file's pages (two bytes), the file, the WAL.
fn file_input(vfs: &MemVfs, p: &Path) -> Vec<u8> {
    let db = read(vfs, p);
    let mut wal = read(vfs, &wal_path(p));
    // The WAL is written ahead with zeros (chapter 8): only the frames
    // that hold something are worth mutating.
    let used = wal.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let fl = platodb_format::wal::FRAME_LEN;
    let hl = platodb_format::wal::WAL_HEADER_LEN;
    let end = if used <= hl {
        used
    } else {
        hl + (used - hl).div_ceil(fl) * fl
    };
    wal.truncate(end.min(wal.len()));
    let pages = (db.len() / platodb_format::PAGE_SIZE) as u16;
    [&pages.to_le_bytes()[..], &db, &wal].concat()
}

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("usage: seeds DIR"));
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance");
    let mut counts = [0usize; 5];
    for f in ["keys.txt", "rows.txt"] {
        let src =
            fs::read_to_string(suite.join("format").join(f)).expect("vectors");
        for l in src.lines().filter(|l| !l.starts_with('#')) {
            if let Some((_, hex)) = l.split_once("=>")
                && let Some(b) = parse_hex(&hex.replace(' ', ""))
            {
                put(&out, "format", &mut counts[0], &b);
            }
        }
    }
    let mut vm: Vec<_> = fs::read_dir(suite.join("vm"))
        .expect("vm folder")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "pasm"))
        .collect();
    vm.sort();
    for f in vm {
        let src = fs::read_to_string(&f).expect("pasm");
        for text in programs(&src) {
            if let Ok(p) = platodb_vm::assemble(&text) {
                put(&out, "program", &mut counts[1], &p.encode());
            }
            put(&out, "asm", &mut counts[2], text.as_bytes());
        }
    }
    let mut sql: Vec<_> = fs::read_dir(suite.join("sql"))
        .expect("sql folder")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    sql.sort();
    for f in sql {
        let src = fs::read_to_string(&f).expect("sql");
        for l in src
            .lines()
            .filter(|l| !l.starts_with("--") && !l.is_empty())
        {
            put(&out, "sql", &mut counts[3], l.as_bytes());
        }
    }
    // Two files: checkpointed (the file alone), and with commits still
    // in the WAL.
    for keep_wal in [false, true] {
        let vfs = MemVfs::new();
        let p = Path::new("seed.db");
        let db = Database::open_with(
            &vfs,
            p,
            Options::default(),
            Box::new(platodb_conformance::HOST),
        )
        .expect("database");
        for s in platodb_conformance::fuzz::SCHEMA {
            let mut st = db.prepare(Source::sql(s)).expect("schema");
            while st.step().expect("step") {}
        }
        if keep_wal {
            put(&out, "file", &mut counts[4], &file_input(&vfs, p));
        } else {
            db.close().expect("close");
            put(&out, "file", &mut counts[4], &file_input(&vfs, p));
        }
    }
    println!(
        "seeds: format {}, program {}, asm {}, sql {}, file {}",
        counts[0], counts[1], counts[2], counts[3], counts[4]
    );
}
