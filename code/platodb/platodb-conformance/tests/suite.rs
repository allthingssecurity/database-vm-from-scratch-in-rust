//! The whole suite as a test, so `cargo test` checks the spec natively;
//! `run.sh` runs the same suite as wasm32-wasip2 under wasmtime.
use platodb_conformance::{
    run_programs_with, run_sql_layout, run_sql_on, run_sql_with, run_suite,
};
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

/// The output without what an intrinsic and its reference program may
/// disagree on: the programs EXPLAIN prints, and the instruction that
/// raised an error.
fn without_places(out: &str) -> String {
    let mut s = String::new();
    let mut explain = false;
    for line in out.lines() {
        if line.starts_with("> ") {
            explain = line.starts_with("> EXPLAIN");
        } else if explain {
            continue;
        }
        match (line.find(": instruction "), line.find("): ")) {
            (Some(a), Some(b)) if b > a => {
                s.push_str(&line[..a]);
                s.push_str(": ");
                s.push_str(&line[b + 3..]);
            }
            _ => s.push_str(line),
        }
        s.push('\n');
    }
    s
}

/// Chapter 14 (spec 9.1): every SQL case gives the same rows, changes,
/// errors and database files when each `index_seek` runs as its reference
/// program in core instructions instead.
#[test]
fn intrinsics_agree_with_their_reference_programs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/sql");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("sql cases")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    let mut statements = 0;
    for f in &files {
        let src = std::fs::read_to_string(f).expect("a case file");
        let (a, n, fa) = run_sql_with(&src, false).expect("intrinsics");
        let (b, _, fb) = run_sql_with(&src, true).expect("reference");
        assert_eq!(without_places(&a), without_places(&b), "{}", f.display());
        assert_eq!(fa, fb, "{}: the files differ", f.display());
        statements += n;
    }
    println!("{} files, {statements} statements: the same", files.len());
}

/// Chapter 19: every SQL case gives the same rows, changes and errors
/// when every table has a column copy and the planner reads copies
/// where it can. A query without ORDER BY may hand out its rows in
/// another order (a copy is read in key order, an index in its own), so
/// each statement's lines are compared as a sorted list.
#[test]
fn column_copies_give_the_same_results() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/sql");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("sql cases")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    let blocks = |out: &str| -> Vec<Vec<String>> {
        let mut v: Vec<Vec<String>> = Vec::new();
        for l in without_places(out).lines() {
            if l.starts_with("> ") || v.is_empty() {
                v.push(Vec::new());
            }
            v.last_mut().expect("a block").push(l.to_string());
        }
        for b in &mut v {
            b[1..].sort();
        }
        v
    };
    let mut statements = 0;
    for f in &files {
        let src = std::fs::read_to_string(f).expect("a case file");
        let (a, n, _) = run_sql_layout(&src, false, false).expect("rows");
        let (b, _, _) = run_sql_layout(&src, false, true).expect("columns");
        let (ba, bb) = (blocks(&a), blocks(&b));
        assert_eq!(ba.len(), bb.len(), "{}", f.display());
        for (x, y) in ba.iter().zip(&bb) {
            assert_eq!(x, y, "{}", f.display());
        }
        statements += n;
    }
    println!("{} files, {statements} statements: the same", files.len());
}

/// Chapter 23: every SQL case gives the same rows, changes, errors and
/// database files with a group table for every GROUP BY and a top-N
/// sorter for every ORDER BY with a constant LIMIT, as with neither
/// (every row sorted, as before chapter 23). Only EXPLAIN's lines and
/// the instruction that raised an error may differ. Both orders hold:
/// a group table hands out its groups in key order, a top-N sorter its
/// rows in key-then-arrival order, as the sorter does.
#[test]
fn group_tables_and_top_n_give_the_same_results() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/sql");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("sql cases")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sql"))
        .collect();
    files.sort();
    let (mut statements, mut grouped, mut topped) = (0, 0, 0);
    for f in &files {
        let src = std::fs::read_to_string(f).expect("a case file");
        let (a, n, fa) =
            run_sql_on(&src, &|db| db.set_sort_methods(false, false))
                .expect("sorted");
        let (b, _, fb) = run_sql_on(&src, &|db| {
            db.set_sort_methods(true, true);
            db.set_always_group_tables(true);
        })
        .expect("hashed");
        assert_eq!(without_places(&a), without_places(&b), "{}", f.display());
        assert_eq!(fa, fb, "{}: the files differ", f.display());
        grouped += b.matches("then group by, in a group table").count();
        topped += b.matches("in a top-N sorter").count();
        statements += n;
    }
    println!(
        "{} files, {statements} statements: the same; EXPLAIN showed {grouped} \
         group tables and {topped} top-N sorters",
        files.len()
    );
    assert!(grouped > 0 && topped > 0);
}

/// Chapter 17 (spec 9.1): every program of the `vm/` cases, its
/// intrinsics replaced by their reference programs, emits the same rows
/// and changes, or fails with the same error; one the verifier rejects
/// with intrinsics it rejects expanded too. Only the edges `expand`
/// counts, and where an error was raised, may differ.
#[test]
fn vm_programs_agree_with_their_reference_programs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../conformance/vm");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .expect("vm cases")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "pasm"))
        .collect();
    files.sort();
    let blocks = |out: &str| -> Vec<String> {
        out.split("== ")
            .skip(1)
            .map(|b| {
                let b = without_places(b);
                match b.find(", ").zip(b.find(" expanded")) {
                    Some((_, e)) => {
                        let s = b[..e].rfind(", ").expect("a count");
                        format!("{}{}", &b[..s], &b[e + 9..])
                    }
                    None => b,
                }
            })
            .collect()
    };
    let mut programs = 0;
    for f in &files {
        let src = std::fs::read_to_string(f).expect("a case file");
        let (a, _) = run_programs_with(&src, false).expect("intrinsics");
        let (b, _) = run_programs_with(&src, true).expect("reference");
        let (a, b) = (blocks(&a), blocks(&b));
        assert_eq!(a.len(), b.len(), "{}", f.display());
        for (x, y) in a.iter().zip(&b) {
            let rejected = |s: &str| {
                s.lines().nth(1).is_some_and(|l| l.starts_with("rejected"))
            };
            if rejected(x) {
                assert!(rejected(y), "{}: {x} but {y}", f.display());
            } else {
                assert_eq!(x, y, "{}", f.display());
            }
            programs += 1;
        }
    }
    println!("{} files, {programs} programs: the same", files.len());
}
