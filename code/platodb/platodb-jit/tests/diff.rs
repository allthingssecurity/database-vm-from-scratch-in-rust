//! Chapter 23: random programs, interpreted and compiled (diff.rs).

// Natively only: a wasm target has no engine to compile with.
#![cfg(not(target_family = "wasm"))]

#[test]
fn random_programs_run_the_same_both_ways() {
    let t = platodb_jit::diff::differential(23, 500);
    eprintln!("{t:?}");
    if let Some(d) = &t.differs {
        panic!("a program ran differently:\n{d}");
    }
    assert!(t.same > 400 && t.out_of_fuel > 5 && t.compiled > 0);
}
