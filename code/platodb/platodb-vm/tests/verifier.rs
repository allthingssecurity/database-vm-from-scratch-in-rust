//! Chapter 11: what the verifier says about the book's own programs, and
//! that a verified run and an unverified one agree on a sample of the
//! damaged and random programs of chapter 9 (the full experiment is
//! `platodb-conformance --verdicts`).
use platodb_conformance::verdicts::verdicts;
use platodb_vm::verify::Back;
use platodb_vm::{assemble, verify};
use std::path::Path;

fn program(dir: &str, name: &str) -> platodb_vm::Program {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir)
        .join(name);
    assemble(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn the_books_programs_verify() {
    let scan = program("ch09-bytecode", "scan.pasm");
    let v = verify(&scan).unwrap();
    // One loop, back from `next c0` at 15 to 5; the data bounds it.
    assert_eq!(v.loops(), &[(15, 5, Back::Cursor(0))]);
    assert_eq!(v.bound(), None);
    for (dir, name, bound) in [
        ("ch09-bytecode", "insert.pasm", 7),
        ("ch09-bytecode", "rotate.pasm", 16),
        ("ch09-bytecode", "add.pasm", 2),
        ("ch10-semantics", "mint.pasm", 8),
    ] {
        let p = program(dir, name);
        assert_eq!(verify(&p).unwrap().bound(), Some(bound), "{name}");
    }
}

#[test]
fn verified_and_unverified_runs_agree() {
    let originals: Vec<Vec<u8>> = ["insert.pasm", "rotate.pasm", "scan.pasm"]
        .iter()
        .map(|n| program("ch09-bytecode", n).encode())
        .collect();
    // verdicts() fails if any verified program runs differently with
    // chapter 9's checks, or takes more steps than its bound.
    let (d, r, _) = verdicts(&originals, 2_000, 2_000).unwrap();
    assert_eq!(d.same, d.verified);
    assert_eq!(r.same, r.verified);
    println!(
        "{} damaged and {} random programs verified; both runs agree",
        d.verified, r.verified
    );
}
