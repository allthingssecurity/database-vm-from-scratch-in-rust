//! Chapter 23: every program of the conformance suite's `vm/` files,
//! interpreted and compiled (from its first instruction), on the same
//! database: the same rows, the same error, the same counts. And every
//! module the JIT makes is valid WebAssembly by `wasmparser`.

// Natively only: a wasm target has no engine to compile with.
#![cfg(not(target_family = "wasm"))]

use platodb_conformance::{HOST, SuiteHost, programs};
use platodb_format::Value;
use platodb_store::{MemVfs, Options, Pager};
use platodb_vm::interp::Stats;
use platodb_vm::jit::{Plan, Tier};
use platodb_vm::{Run, assemble, verify};
use std::path::Path;
use std::sync::Arc;

/// What a run printed and counted, without the counts only compiled
/// code changes: its entries, the instructions it ran and the checks
/// of the fuel, one per block instead of one per instruction.
type Outcome = (Vec<Vec<Value>>, Option<String>, Stats);

/// Runs `p` interpreted on the file in `vfs[0]` and compiled on the same
/// file in `vfs[1]`: two copies, which stay the same while the two runs
/// of every program do the same.
pub fn run_both(
    vfs: &[MemVfs; 2],
    path: &Path,
    p: &platodb_vm::Program,
    fuel: u64,
) -> (Outcome, Outcome) {
    let mut out = Vec::new();
    for (vfs, after) in vfs.iter().zip([None, Some(0)]) {
        let v = verify(p).expect("verified");
        let mut pager = Pager::open(vfs, path, Options::default()).unwrap();
        let mut host = SuiteHost(platodb_vm::Fixed { fuel, ..HOST });
        let mut rows = Vec::new();
        let mut err = None;
        let mut stats = Stats::default();
        match Run::new(&v, &[], &mut host) {
            Err(e) => err = Some(e.to_string()),
            Ok(mut r) => {
                let tier = after.map(|after| Tier {
                    engine: platodb_jit::engine().unwrap(),
                    after,
                });
                r.set_tier(tier, Arc::default());
                loop {
                    match r.resume(p, &mut pager, &mut host, false) {
                        Ok(Some(row)) => rows.push(row),
                        Ok(None) => break,
                        Err(e) => {
                            err = Some(e.to_string());
                            break;
                        }
                    }
                }
                stats = r.stats();
            }
        }
        pager.close().unwrap();
        out.push((rows, err, stats));
    }
    let b = out.pop().unwrap();
    (out.pop().unwrap(), b)
}

/// The counts both must share.
pub fn same(a: &Stats, b: &Stats) -> Stats {
    let mut x = *b;
    x.compiled = a.compiled;
    x.entries = a.entries;
    x.checks = a.checks;
    x.fuel_checks = a.fuel_checks;
    x
}

#[test]
fn every_suite_program_compiled_gives_the_same() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/vm");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "pasm"))
        .collect();
    files.sort();
    let (mut programs_run, mut compiled_steps, mut all_steps) = (0, 0, 0);
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        // Each file on its own database, as the suite runs it.
        let vfs = [MemVfs::new(), MemVfs::new()];
        let path = Path::new("case.db");
        for v in &vfs {
            Pager::create(v, path, Options::default())
                .and_then(|p| p.close())
                .unwrap();
        }
        for text in programs(&src) {
            let p = assemble(&text).unwrap();
            if verify(&p).is_err() {
                continue;
            }
            let w = platodb_jit::compile(&p, &Plan::new(&p));
            wasmparser::Validator::new()
                .validate_all(&w.bytes)
                .unwrap_or_else(|e| panic!("{}: {}: {e}", f.display(), p.name));
            let (i, c) = run_both(&vfs, path, &p, HOST.fuel);
            let name = format!("{} {}", f.display(), p.name);
            assert_eq!(i.0, c.0, "{name}: rows");
            assert_eq!(i.1, c.1, "{name}: error");
            assert_eq!(i.2, same(&i.2, &c.2), "{name}: counts");
            programs_run += 1;
            compiled_steps += c.2.compiled;
            all_steps += c.2.steps;
        }
    }
    eprintln!(
        "{} programs both ways; compiled code ran {compiled_steps} of \
         their {all_steps} instructions",
        programs_run
    );
    assert!(programs_run > 50 && compiled_steps > 0);
}
