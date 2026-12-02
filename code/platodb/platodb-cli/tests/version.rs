//! Runs the real binary, the way a reader does. The expected bytes are the
//! same on every OS: one line, ending in LF, never CRLF.
use std::process::Command;

fn platodb(arg: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_platodb"))
        .arg(arg)
        .output()
        .expect("the platodb binary runs")
}

#[test]
fn prints_its_version() {
    let out = platodb("--version");
    assert!(out.status.success());
    let expected = format!("platodb {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(out.stdout, expected.as_bytes());
}

#[test]
fn rejects_an_unknown_argument() {
    let out = platodb("--frobnicate");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.starts_with("platodb: unknown argument '--frobnicate'"));
}
