//! Chapter 3 through the real binary: a new file's header, a key's
//! bytes, and a damaged header rejected. The expected text is the same on
//! every OS.
use std::path::PathBuf;
use std::process::{Command, Output};

fn platodb(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_platodb"))
        .args(args)
        .output()
        .expect("the platodb binary runs")
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

/// A fresh path in the OS's temporary folder, unique per test.
fn temp_db(name: &str) -> PathBuf {
    let p = std::env::temp_dir()
        .join(format!("platodb-{}-{name}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
    p
}

#[test]
fn init_then_inspect() {
    let p = temp_db("init");
    let path = p.to_str().unwrap();
    assert!(platodb(&["init", path]).status.success());
    let out = platodb(&["inspect", path]);
    assert!(out.status.success());
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "magic           platodb format 1",
            "page size       4096",
            "read version    1",
            "write version   1",
            "change counter  1",
            "page count      1",
            "free list       head 0, 0 pages",
            "catalog root    0",
            "kv root         0",
            "application id  0",
            "user version    0",
            "writer version  1000 (platodb 0.1.0)",
            "header crc32c   0xda184b26 ok",
            "wal             empty (seq 0, scan stopped: no header)",
        ]
    );
    // init never overwrites.
    assert!(!platodb(&["init", path]).status.success());
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}

#[test]
fn one_flipped_bit_in_the_header_is_an_error() {
    let p = temp_db("flip");
    let path = p.to_str().unwrap();
    platodb(&["init", path]);
    assert!(platodb(&["debug", "flip", path, "28"]).status.success());
    let out = platodb(&["inspect", path]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.ends_with(
        "page 0: checksum mismatch (stored 0xda184b26, \
         computed 0x5b613c02)\n"
    ));
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}

#[test]
fn key_bytes() {
    let out = platodb(&["debug", "key", "42", "Pune", "desc:ts:0"]);
    assert_eq!(
        stdout(&out),
        "42               int        15 2a\n\
         'Pune'           text       30 50 75 6e 65 00 01\n\
         desc:ts:0        timestamp  cd 7f ff ff ff ff ff ff ff\n\
         key 152a3050756e650001cd7fffffffffffffff (18 bytes)\n"
    );
    let out = platodb(&["debug", "decode", "152a3050756e650001"]);
    assert_eq!(stdout(&out), "(42, 'Pune')\n");
    let out = platodb(&["debug", "decode", "152a30"]);
    assert_eq!(out.status.code(), Some(1));
}
