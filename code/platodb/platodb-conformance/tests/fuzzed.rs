//! Chapter 24: every input the fuzzer found a bug with, kept in
//! `fuzz/regress/TARGET/`, run again through the same check on the
//! stable compiler, so `cargo test` keeps each bug fixed. With
//! FUZZ_INPUTS=DIR, the inputs in DIR/TARGET/ too (a corpus).
use platodb_conformance::fuzz;
use std::path::Path;

type Check = fn(&[u8]) -> Result<(), String>;

const TARGETS: [(&str, Check); 5] = [
    ("format", fuzz::format),
    ("program", fuzz::program),
    ("asm", fuzz::asm),
    ("file", fuzz::file),
    ("sql", fuzz::sql),
];

fn replay(root: &Path) -> usize {
    let mut n = 0;
    for (name, check) in TARGETS {
        let Ok(dir) = std::fs::read_dir(root.join(name)) else {
            continue;
        };
        let mut files: Vec<_> = dir.map(|e| e.expect("entry").path()).collect();
        files.sort();
        for f in files {
            let data = std::fs::read(&f).expect("input");
            if let Err(e) = check(&data) {
                panic!("{}: {e}", f.display());
            }
            n += 1;
        }
    }
    n
}

#[test]
fn found_by_the_fuzzer() {
    let n =
        replay(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../fuzz/regress"));
    println!("{n} inputs replayed");
    if let Ok(dir) = std::env::var("FUZZ_INPUTS") {
        println!("{} more from {dir}", replay(Path::new(&dir)));
    }
}
