//! Spec 7.5: disassembling a program and assembling the text again gives
//! the same bytes. And spec 6.7: the loader never panics, and whatever it
//! accepts has exactly one encoding, its own bytes.
use platodb_conformance::corpus::{Rng, damaged, random_program};
use platodb_vm::{Program, assemble, disassemble};
use std::collections::BTreeMap;
use std::path::Path;

/// Every check of spec 7.5 on one program.
fn round_trip(p: &Program) {
    let bytes = p.encode();
    let loaded = Program::decode(&bytes).expect("its own bytes load");
    assert_eq!(loaded.encode(), bytes);
    let text = disassemble(&loaded);
    let again = assemble(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert_eq!(again.encode(), bytes, "{text}");
    assert_eq!(disassemble(&again), text);
}

/// The chapters' programs and every conformance program.
fn known_sources() -> Vec<String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for dir in [
        "../../ch09-bytecode",
        "../../ch10-semantics",
        "../../ch12-catalog",
        "../conformance/vm",
        "../conformance/kv",
    ] {
        let mut files: Vec<_> = std::fs::read_dir(base.join(dir))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "pasm"))
            .collect();
        files.sort();
        for f in files {
            let src = std::fs::read_to_string(f).unwrap();
            for part in src.split("\n.program").skip(1) {
                out.push(format!(".program{part}"));
            }
            if !src.contains("\n.program") {
                out.push(src);
            }
        }
    }
    out
}

#[test]
fn known_programs_round_trip() {
    let all = known_sources();
    for src in &all {
        round_trip(&assemble(src).unwrap_or_else(|e| panic!("{e}\n{src}")));
    }
    println!("{} hand-written programs round-trip", all.len());
}

#[test]
fn random_programs_round_trip() {
    let mut r = Rng(9);
    let n = 2000;
    let mut instructions = 0;
    for _ in 0..n {
        let p = random_program(&mut r);
        instructions += p.code.len();
        round_trip(&p);
    }
    println!("{n} random programs ({instructions} instructions) round-trip");
}

/// What part of the loader rejected a damaged file.
fn kind(what: &str) -> &'static str {
    let has = |w: &str| what.contains(w);
    if has("magic") {
        "magic"
    } else if has("version") || has("flags") {
        "version or flags"
    } else if has("opcode") {
        "unknown opcode"
    } else if has("out of range") || has("slot") {
        "operand out of range"
    } else if has("section") || has("unexpected bytes") || has("cut") {
        "section order or length"
    } else if has("varint") || has("row") || has("truncated") {
        "a number or a constant"
    } else {
        "a name, register or cursor declaration"
    }
}

/// Damaged `.pbc` files with a correct checksum, as an attacker (or a
/// bug) would write them: the loader rejects or accepts each, and what
/// it accepts encodes back to exactly the bytes it was given.
#[test]
fn damaged_programs() {
    // The chapter's three programs.
    let originals: Vec<Vec<u8>> = known_sources()
        .iter()
        .map(|s| assemble(s).unwrap())
        .filter(|p| ["scan", "insert", "rotate"].contains(&p.name.as_str()))
        .map(|p| p.encode())
        .collect();
    assert_eq!(originals.len(), 3);
    let n = 10_000;
    let (mut loaded, mut unsealed) = (0, 0);
    let mut why: BTreeMap<String, u32> = BTreeMap::new();
    for [file0, file] in damaged(&originals, n, 11) {
        // Without a matching checksum, nothing gets past the first check.
        if Program::decode(&file0).is_err() {
            unsealed += 1;
        }
        match Program::decode(&file) {
            Ok(p) => {
                loaded += 1;
                assert_eq!(p.encode(), file, "one encoding per program");
                round_trip(&p);
            }
            Err(e) => {
                *why.entry(kind(&e.what).to_string()).or_default() += 1;
            }
        }
    }
    println!(
        "{n} damaged programs: {unsealed} rejected by the checksum alone; \
         with the checksum fixed, {} rejected, {loaded} loaded",
        n - loaded
    );
    for (kind, count) in &why {
        println!("  {count:>5}  {kind}");
    }
}
