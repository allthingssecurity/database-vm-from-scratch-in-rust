//! The VM's conformance cases, `conformance/vm/*.pasm`: each file is a
//! series of programs, each starting at its `.program` line, run in order
//! on one new database. What they print must equal the `.expected` file
//! byte for byte. Chapter 10 turns these into the suite that every build,
//! native and WebAssembly, must pass.
use platodb_store::{MemVfs, Options, Pager};
use platodb_vm::{assemble, run};
use std::path::Path;

fn count(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// The text of `src` split at each `.program` line.
fn programs(src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut head = String::new();
    for line in src.lines() {
        if line.starts_with(".program") {
            out.push(String::new());
        }
        let part = out.last_mut().unwrap_or(&mut head);
        part.push_str(line);
        part.push('\n');
    }
    out
}

pub fn run_case(src: &str) -> String {
    let vfs = MemVfs::new();
    let path = Path::new("case.db");
    Pager::create(&vfs, path, Options::default())
        .and_then(|p| p.close())
        .expect("a new database");
    let mut out = String::new();
    for text in programs(src) {
        let p = assemble(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        out.push_str(&format!("== {}\n", p.name));
        let mut pager =
            Pager::open(&vfs, path, Options::default()).expect("open");
        let mut emit = |row: &[platodb_format::Value]| {
            let s: Vec<String> = row.iter().map(|v| v.to_string()).collect();
            out.push_str(&format!("({})\n", s.join(", ")));
        };
        let r = run(&p, &mut pager, &[], false, &mut emit);
        match r {
            Ok(s) => out.push_str(&format!(
                "{}, {}\n",
                count(s.rows, "row"),
                count(s.changes, "change")
            )),
            Err(e) => out.push_str(&format!("{e}\n")),
        }
        pager.close().expect("close");
    }
    out
}

#[test]
fn conformance_cases() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/vm");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("conformance/vm")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "pasm"))
        .collect();
    names.sort();
    let mut programs_run = 0;
    for case in &names {
        let src = std::fs::read_to_string(case).unwrap();
        let want =
            std::fs::read_to_string(case.with_extension("expected")).unwrap();
        let got = run_case(&src);
        assert_eq!(got, want, "{}", case.display());
        programs_run += programs(&src).len();
    }
    println!(
        "{} conformance files, {programs_run} programs: output as expected",
        names.len()
    );
}
