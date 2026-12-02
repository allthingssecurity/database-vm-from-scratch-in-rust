//! Chapter 4 through the real binary. The workload is seeded and the
//! counts do not depend on timing, so the expected text is the same on
//! every OS (and pins the replacement policies' behaviour).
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
fn grow_and_measure_the_pool() {
    let p = temp_db("cache");
    let path = p.to_str().unwrap();
    stdout(&platodb(&["init", path]));
    let grown = stdout(&platodb(&["debug", "grow", path, "50", "frames=8"]));
    assert!(grown.ends_with(
        "50 pages added, 51 in all; 8 written at commit, 42 by eviction\n"
    ));
    let args = ["debug", "cache", path, "frames=10", "lookups=2000"];
    let scans = stdout(&platodb(&[&args[..], &["scans=10"]].concat()));
    assert!(scans.ends_with(
        "lru            1036            964    51.80%        1445\n\
         clock           998           1002    49.90%        1479\n\
         2q             1131            869    56.55%        1304\n"
    ));
    let once =
        stdout(&platodb(&[&args[..], &["scans=10", "once=yes"]].concat()));
    assert!(once.ends_with(
        "lru            1053            947    52.65%        1357\n\
         clock          1009            991    50.45%        1400\n\
         2q             1140            860    57.00%        1269\n"
    ));
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}

#[test]
fn a_damaged_page_is_named() {
    let p = temp_db("pages");
    let path = p.to_str().unwrap();
    stdout(&platodb(&["init", path]));
    stdout(&platodb(&["debug", "grow", path, "3"]));
    stdout(&platodb(&[
        "debug",
        "flip",
        path,
        &(2 * 4096 + 100).to_string(),
    ]));
    let out = platodb(&["debug", "pages", path]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.starts_with("platodb: page 2: checksum mismatch"),
        "{err}"
    );
    std::fs::remove_file(&p).unwrap();
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
}
