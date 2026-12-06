//! The whole suite as a test, so `cargo test` checks the spec natively;
//! `run.sh` runs the same suite as wasm32-wasip2 under wasmtime.
use platodb_conformance::run_suite;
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
