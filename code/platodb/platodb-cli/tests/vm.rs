//! Chapter 9 through the real binary: assemble the chapter's programs,
//! run them on a file of sessions, and disassemble and reassemble them
//! to the same bytes.
use std::path::{Path, PathBuf};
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

fn temp(name: &str) -> PathBuf {
    let p = std::env::temp_dir()
        .join(format!("platodb-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::remove_file(format!("{}-wal", p.display()));
    p
}

fn program(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ch09-bytecode")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[test]
fn scan_insert_rotate() {
    let db = temp("vm.db");
    let f = db.to_str().unwrap();
    stdout(&platodb(&["init", f]));
    stdout(&platodb(&["debug", "load", f, "1000"]));
    let pbc = temp("scan.pbc");
    let out = stdout(&platodb(&[
        "asm",
        &program("scan.pasm"),
        pbc.to_str().unwrap(),
    ]));
    assert!(out.ends_with(
        "100 bytes; 17 instructions, 11 registers, 0 constants, 1 cursor\n"
    ));
    let scan = |from: &str, to: &str| {
        stdout(&platodb(&[
            "run",
            f,
            pbc.to_str().unwrap(),
            from,
            to,
            "ts:1796428800000000",
        ]))
    };
    let before = scan("'Q'", "'R'");
    assert!(
        before.ends_with("2 rows, 0 changes, 127 instructions\n"),
        "{before}"
    );
    let insert = program("insert.pasm");
    let args = ["'Q-new'", "7", "ts:1796256000000000"];
    let o = stdout(&platodb(&[&["run", f, &insert][..], &args].concat()));
    assert_eq!(o, "0 rows, 1 change, 7 instructions\n");
    let again = platodb(&[&["run", f, &insert][..], &args].concat());
    assert!(!again.status.success());
    let err = String::from_utf8_lossy(&again.stderr);
    assert!(err.contains("error 23505"), "{err}");
    let o = stdout(&platodb(&[
        "run",
        f,
        &program("rotate.pasm"),
        "'Q-new'",
        "'Q-newer'",
    ]));
    assert_eq!(
        o,
        "('Q-newer', 7, ts:1796256000000000)\n1 row, 2 changes, 14 instructions\n"
    );
    let after = scan("'Q'", "'R'");
    assert!(after.contains("('Q-newer', 7, ts:1796256000000000)"));
    let text = stdout(&platodb(&["disasm", pbc.to_str().unwrap()]));
    let pasm = temp("scan2.pasm");
    std::fs::write(&pasm, text).unwrap();
    let pbc2 = temp("scan2.pbc");
    stdout(&platodb(&[
        "asm",
        pasm.to_str().unwrap(),
        pbc2.to_str().unwrap(),
    ]));
    assert_eq!(std::fs::read(&pbc).unwrap(), std::fs::read(&pbc2).unwrap());
}
