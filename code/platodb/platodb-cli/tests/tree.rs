//! Chapter 5 through the real binary: the kv commands, a seeded load,
//! the tree's shape and the checker. The sessions come from a fixed seed
//! and every number is a count, so the text is the same on every OS.
use std::path::PathBuf;
use std::process::{Command, Output};

fn platodb(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_platodb"))
        .args(args)
        .env_remove("PLATODB_TRACE")
        .output()
        .expect("the platodb binary runs")
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn temp_db(name: &str) -> PathBuf {
    let p = std::env::temp_dir()
        .join(format!("platodb-{}-{name}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
    p
}

#[test]
fn kv_put_get_scan_delete() {
    let p = temp_db("kv");
    let f = p.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    for (k, v) in [("bob", "2"), ("alice", "1"), ("carol", "3")] {
        assert_eq!(stdout(&platodb(&["kv", "put", f, k, v])), "inserted\n");
    }
    assert_eq!(
        stdout(&platodb(&["kv", "put", f, "bob", "20"])),
        "replaced\n"
    );
    assert_eq!(stdout(&platodb(&["kv", "get", f, "bob"])), "(20)\n");
    assert_eq!(
        stdout(&platodb(&["kv", "scan", f, "from=b", "reverse=yes"])),
        "('carol') => (3)\n('bob') => (20)\n2 keys\n"
    );
    assert_eq!(stdout(&platodb(&["kv", "del", f, "alice"])), "deleted\n");
    assert!(!platodb(&["kv", "get", f, "alice"]).status.success());
    let check = stdout(&platodb(&["debug", "check", f]));
    assert!(check.ends_with(
        ": ok, 2 keys, height 1; pages: 1 tree, 0 overflow, 0 free\n"
    ));
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}

#[test]
fn a_seeded_load_has_the_same_shape_everywhere() {
    let p = temp_db("load");
    let f = p.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    let load = stdout(&platodb(&["debug", "load", f, "20000", "frames=64"]));
    assert_eq!(
        load,
        "20000 sessions put (random order, seed 1): file has 319 pages\n\
         pool of 64 frames: 9099 reads, 9417 writes (9353 by eviction)\n\
         wal: 319 frames written, 9099 pages written again in place, 1 \
         commit, 2 syncs\n"
    );
    let del = stdout(&platodb(&["debug", "delete", f, "20000", "50"]));
    assert_eq!(del, "9915 sessions deleted; file has 319 pages\n");
    let tree = stdout(&platodb(&["debug", "tree", f]));
    assert!(
        tree.starts_with("tree at page 1: height 2, 10085 keys\n"),
        "{tree}"
    );
    let check = stdout(&platodb(&["debug", "check", f]));
    assert!(check.contains(": ok, 10085 keys, height 2;"), "{check}");
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}

/// The bytes of a small leaf page, pinned by a conformance vector.
#[test]
fn leaf_page_bytes_match_the_conformance_vector() {
    let p = temp_db("leaf");
    let f = p.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    stdout(&platodb(&["kv", "put", f, "2", "20"]));
    stdout(&platodb(&["kv", "put", f, "1", "10", "'one'"]));
    stdout(&platodb(&["kv", "put", f, "3", "30"]));
    let got = stdout(&platodb(&["debug", "dump", f, "4096", "32"]))
        + &stdout(&platodb(&["debug", "dump", f, "8160", "32"]));
    let vector = include_str!("../../conformance/store/leaf.txt");
    let want: String = vector
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(got, want);
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}
