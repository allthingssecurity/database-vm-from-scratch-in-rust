//! `cargo run --release -p platodb-jit --example diff [COUNT] [SEED]`:
//! COUNT random programs (default 10,000) from SEED (default 23), each
//! interpreted and compiled; prints the tally, and the first program
//! whose two runs differ, if one does (chapter 23).

#[cfg(target_family = "wasm")]
fn main() {}

// Natively only: a wasm target has no engine to compile with.
#[cfg(not(target_family = "wasm"))]
fn main() {
    let mut args = std::env::args().skip(1);
    let count = args.next().map_or(10_000, |a| a.parse().expect("COUNT"));
    let seed = args.next().map_or(23, |a| a.parse().expect("SEED"));
    let t = platodb_jit::diff::differential(seed, count);
    println!("random programs: {}, seed {seed}", t.programs);
    println!("rejected by the verifier: {}", t.rejected);
    println!(
        "the same rows, error and counts both ways: {} ({} ended in an \
         error, {} of them out of fuel)",
        t.same, t.errors, t.out_of_fuel
    );
    println!(
        "instructions run: {}, by compiled code: {}, entries into it: {}",
        t.instructions, t.compiled, t.entries
    );
    match &t.differs {
        None => println!("programs that ran differently: 0"),
        Some(d) => {
            println!("a program that ran differently:\n{d}");
            std::process::exit(1);
        }
    }
}
