//! The whole suite as a test, so `cargo test` checks the spec natively;
//! `run.sh` runs the same suite as wasm32-wasip2 under wasmtime.
use platodb_conformance::{run_sql_with, run_suite};
use std::path::Path;

#[test]
fn every_case_gives_the_expected_bytes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance");
    let r = run_suite(&root).expect("the suite's files");
    for f in &r.files {
        assert!(f.failure.is_none(), "{}: {:?}", f.name, f.failure);
    }
    println!("{} files, {} cases: all pass", r.files.len(), r.cases());
}

/// The output without what an intrinsic and its reference program may
/// disagree on: the programs EXPLAIN prints, and the instruction that
/// raised an error.
fn without_places(out: &str) -> String {
    let mut s = String::new();
    let mut explain = false;
    for line in out.lines() {
        if line.starts_with("> ") {
            explain = line.starts_with("> EXPLAIN");
        } else if explain {
            continue;
        }
        match (line.find(": instruction "), line.find("): ")) {
            (Some(a), Some(b)) if b > a => {
                s.push_str(&line[..a]);
                s.push_str(": ");
                s.push_str(&line[b + 3..]);
            }
            _ => s.push_str(line),
        }
        s.push('\n');
    }
    s
}

/// Chapter 14 (spec 9.1): every SQL case gives the same rows, changes,
/// errors and database files when each `index_seek` runs as its reference
/// program in core instructions instead.
#[test]
fn intrinsics_agree_with_their_reference_programs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/sql");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("sql cases")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    let mut statements = 0;
    for f in &files {
        let src = std::fs::read_to_string(f).expect("a case file");
        let (a, n, fa) = run_sql_with(&src, false).expect("intrinsics");
        let (b, _, fb) = run_sql_with(&src, true).expect("reference");
        assert_eq!(without_places(&a), without_places(&b), "{}", f.display());
        assert_eq!(fa, fb, "{}: the files differ", f.display());
        statements += n;
    }
    println!("{} files, {statements} statements: the same", files.len());
}
