//! Chapter 12 through the real binary: keyspaces in the catalog, the
//! key-value front end, explain, and `check` walking every keyspace.
use std::path::PathBuf;
use std::process::{Command, Output};

fn platodb(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_platodb"))
        .args(args)
        .env_remove("PLATODB_TRACE")
        .env("PLATODB_SYNC", "off")
        .output()
        .expect("the platodb binary runs")
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn temp(name: &str) -> PathBuf {
    let p = std::env::temp_dir()
        .join(format!("platodb-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
    p
}

#[test]
fn keyspaces_requests_and_check() {
    let db = temp("front.db");
    let f = db.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    let create = ["keyspace", "create", f, "sessions", "key=text"];
    stdout(&platodb(&[&create[..], &["value=int,timestamp"]].concat()));
    let out =
        stdout(&platodb(&["kv", "put", f, "sessions", "'Qa'", "7", "ts:5"]));
    assert!(out.contains("1 change"), "{out}");
    let out = stdout(&platodb(&["kv", "get", f, "sessions", "'Qa'"]));
    assert!(out.starts_with("(7, ts:5)\n"), "{out}");
    // Chapter 5's form still reaches the kv tree.
    stdout(&platodb(&["kv", "put", f, "alice", "1"]));
    assert_eq!(stdout(&platodb(&["kv", "get", f, "alice"])), "(1)\n");
    let out = stdout(&platodb(&["explain", f, "get", "sessions"]));
    assert!(out.contains("seek_eq c0, r1, L8"), "{out}");
    let out = stdout(&platodb(&["check", f]));
    assert!(out.contains(": ok, 3 keys"), "{out}");
    let bad = platodb(&["kv", "put", f, "sessions", "1", "2", "3"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("42804"));
    stdout(&platodb(&["keyspace", "drop", f, "sessions"]));
    let out = stdout(&platodb(&["check", f]));
    assert!(out.contains("1 free"), "{out}");
}
