//! The VM's conformance cases, `conformance/vm/*.pasm`, each with its
//! `.expected` output. Chapter 10 moved the runner into the crate
//! `platodb-conformance`, which runs the whole suite; this test keeps
//! chapter 9's view of it: the VM's files only.
use platodb_conformance::run_suite;
use std::path::Path;

#[test]
fn conformance_cases() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance");
    let r = run_suite(&root).expect("the suite's files");
    let vm: Vec<_> = r
        .files
        .iter()
        .filter(|f| f.name.starts_with("vm/"))
        .collect();
    for f in &vm {
        assert!(f.failure.is_none(), "{}: {:?}", f.name, f.failure);
    }
    let programs: usize = vm.iter().map(|f| f.cases).sum();
    println!(
        "{} conformance files, {programs} programs: output as expected",
        vm.len()
    );
}
