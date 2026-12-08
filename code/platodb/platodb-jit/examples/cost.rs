//! `cargo run --release -p platodb-jit --example cost [--time] FILE.pasm...`
//! (chapter 23): what compiling each program of the files costs. Without
//! `--time`, counts only: its instructions, how many compile, in how
//! many blocks, and the WebAssembly's bytes and instructions. With
//! `--time` (the Linux lab VM only, as timing.sh runs it), the median of
//! 21 timings, in microseconds, of writing the WebAssembly, of
//! wasmtime's compiling it to machine code, and of making an instance;
//! then each program is run interpreted and compiled, 11 times each,
//! and the break-even point is printed: how many instructions a program
//! must run before compiling it has paid for itself.

// Natively only: a wasm target has no engine to compile with.
#![cfg_attr(target_family = "wasm", allow(dead_code, unused_imports))]

#[cfg(not(target_family = "wasm"))]
use platodb_jit::diff::run;
use platodb_vm::jit::{Engine, Plan};
use std::time::Instant;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Microseconds `f` takes, the median of `n` calls.
fn time(n: usize, mut f: impl FnMut()) -> f64 {
    median(
        (0..n)
            .map(|_| {
                let t = Instant::now();
                f();
                t.elapsed().as_secs_f64() * 1e6
            })
            .collect(),
    )
}

#[cfg(target_family = "wasm")]
fn main() {}

#[cfg(not(target_family = "wasm"))]
fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let timed = args.first().is_some_and(|a| a == "--time");
    if timed {
        args.remove(0);
    }
    let native = platodb_jit::engine().expect("wasmtime");
    for f in &args {
        let src = std::fs::read_to_string(f).expect("a .pasm file");
        for text in platodb_conformance::programs(&src) {
            let p = platodb_vm::assemble(&text).expect("assembly");
            if platodb_vm::verify(&p).is_err() {
                continue;
            }
            let plan = Plan::new(&p);
            let w = platodb_jit::compile(&p, &plan);
            println!(
                "{}: {} instructions, {} compiled, {} blocks; {} bytes of \
                 WebAssembly, {} instructions",
                p.name,
                p.code.len(),
                plan.count_compiled(),
                plan.blocks(),
                w.bytes.len(),
                w.ops
            );
            if !timed {
                continue;
            }
            let write = time(21, || {
                std::hint::black_box(platodb_jit::compile(&p, &plan));
            });
            let cranelift = time(21, || {
                std::hint::black_box(native.compile(&p, &plan).unwrap());
            });
            let m = native.compile(&p, &plan).unwrap();
            let inst = time(21, || {
                std::hint::black_box(m.instance(&p).unwrap());
            });
            println!(
                "  write {write:.1} us, compile {cranelift:.1} us (with the \
                 writing), instance {inst:.1} us"
            );
            // Runs on an empty database: for programs that need no table.
            let fuel = 1_000_000_000;
            let first = run(&p, fuel, None);
            if let Some(e) = &first.error {
                println!("  not run here (it needs its tables): {e}");
                continue;
            }
            let steps = first.stats.steps;
            let int = time(11, || {
                std::hint::black_box(run(&p, fuel, None));
            });
            let jit = time(11, || {
                std::hint::black_box(run(&p, fuel, Some(0)));
            });
            let per = |t: f64| t * 1e3 / steps as f64;
            let compiled = jit - cranelift - inst;
            println!(
                "  {steps} instructions: interpreted {int:.1} us ({:.2} ns \
                 each), compiled {jit:.1} us with the compiling, {compiled:.1} \
                 us without ({:.2} ns each)",
                per(int),
                per(compiled)
            );
            let saved = per(int) - per(compiled);
            if saved > 0.0 {
                let even = (cranelift + inst) * 1e3 / saved;
                println!("  break-even after {even:.0} instructions");
            } else {
                println!("  no break-even: compiled code is not faster here");
            }
        }
    }
}
