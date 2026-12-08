//! `cargo run -p platodb-jit --example wat FILE.pasm [PROGRAM]`: the
//! WebAssembly the JIT writes for each program of the file (or the one
//! named), in the text format, after a line of counts (chapter 23).

use platodb_vm::jit::Plan;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let src = std::fs::read_to_string(&args[0]).expect("a .pasm file");
    for text in platodb_conformance::programs(&src) {
        let p = platodb_vm::assemble(&text).expect("assembly");
        if args.get(1).is_some_and(|n| *n != p.name) {
            continue;
        }
        if let Err(e) = platodb_vm::verify(&p) {
            println!(";; {}: rejected, not compiled: {e}", p.name);
            continue;
        }
        let plan = Plan::new(&p);
        let w = platodb_jit::compile(&p, &plan);
        println!(
            ";; {}: {} of {} instructions compiled, in {} blocks; {} bytes, \
             {} WebAssembly instructions",
            p.name,
            plan.count_compiled(),
            p.code.len(),
            plan.blocks(),
            w.bytes.len(),
            w.ops
        );
        println!("{}", wasmprinter::print_bytes(&w.bytes).expect("valid"));
    }
}
