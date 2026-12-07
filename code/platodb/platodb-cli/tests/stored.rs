//! Chapter 11 through the real binary: verify, store a program in the
//! database file, call it by name; and a hostile program written into a
//! file's catalog behind platodb's back is rejected when it is called.
use platodb_store::{Options, OsVfs, Pager};
use platodb_vm::{assemble, stored};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn platodb(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_platodb"))
        .args(args)
        .env_remove("PLATODB_TRACE")
        .env_remove("PLATODB_VERIFY")
        .env_remove("PLATODB_FUEL")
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

fn scan() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ch09-bytecode/scan.pasm")
        .to_string_lossy()
        .into_owned()
}

#[test]
fn store_and_call() {
    let db = temp("stored.db");
    let f = db.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    stdout(&platodb(&["debug", "load", f, "1000"]));
    let out = stdout(&platodb(&["store", f, &scan()]));
    assert!(out.starts_with("stored scan: 100 bytes, verified"), "{out}");
    let args = ["'Q'", "'R'", "ts:1796428800000000"];
    let run = stdout(&platodb(&[&["run", f, &scan()][..], &args].concat()));
    let call = stdout(&platodb(&[&["call", f, "scan"][..], &args].concat()));
    assert_eq!(run, call);
    assert_eq!(
        stdout(&platodb(&["programs", f])),
        "scan  100 bytes\n1 stored program\n"
    );
    // The catalog's page and key are accounted for: 1,000 sessions and
    // one stored program.
    let check = stdout(&platodb(&["check", f]));
    assert!(check.contains(": ok, 1001 keys,"), "{check}");
}

#[test]
fn a_hostile_stored_program_is_rejected_at_call() {
    let db = temp("hostile.db");
    let f = db.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    let p = assemble(
        ".program peek\n.reg r0 bytes\n.cursor c0 kv read\n\
         begin read\nkey r0, c0\nemit r0..r0\n",
    )
    .unwrap();
    // Written straight into the catalog, never verified.
    let mut pager = Pager::open(&OsVfs, &db, Options::default()).unwrap();
    stored::put_raw(&mut pager, "peek", &p.encode()).unwrap();
    pager.close().unwrap();
    let o = platodb(&["call", f, "peek"]);
    assert!(!o.status.success());
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "platodb: rejected 24000: instruction 1 (key r0, c0): \
         cursor c0 is not open\n"
    );
}
