//! Chapter 7 through the real binary: the Hermitage tests, each one two
//! or three `platodb session` processes on one file, driven step by step
//! (`platodb debug hermitage`). The steps are sent in a fixed order and
//! each answer is awaited, so the transcript is the same on every run
//! and every OS: the byte-range locks of each OS decide the busy steps.
use std::process::Command;

#[test]
fn hermitage_in_separate_processes() {
    let dir = std::env::temp_dir()
        .join(format!("platodb-{}-hermitage", std::process::id()));
    let o = Command::new(env!("CARGO_BIN_EXE_platodb"))
        .args(["debug", "hermitage"])
        .arg(&dir)
        .env_remove("PLATODB_TRACE")
        .output()
        .expect("the platodb binary runs");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8(o.stdout).unwrap();
    let summary = out.split("== summary\n").nth(1).expect("a summary");
    for t in [
        "G0", "G1a", "G1b", "G1c", "OTV", "PMP", "P4", "G-single", "G2-item",
        "G2",
    ] {
        let line = summary.lines().find(|l| l.split(' ').next() == Some(t));
        assert_eq!(
            line.map(|l| l.split_whitespace().nth(1)),
            Some(Some("prevented")),
            "{t}\n{out}"
        );
    }
    // The long reader keeps its snapshot through three commits and a
    // checkpoint, which copies only what that snapshot holds.
    let reader = out.split("== platodb reader").nth(1).unwrap();
    let gets: Vec<&str> = reader
        .lines()
        .filter(|l| l.contains("T1> get 1"))
        .map(|l| l.rsplit("  ").next().unwrap().trim())
        .collect();
    assert_eq!(gets, ["1 = 11", "1 = 11", "1 = 13"], "{reader}");
}
