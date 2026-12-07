//! `platodb-conformance [DIR] [--transcript FILE]`: runs the suite in DIR
//! (default `conformance`) and prints one line per file and a total.
//! Exit status 1 if any case differs from its expected output.
//!
//! `--about` prints what differs from build to build below the spec: the
//! target, the NaN the CPU makes, and the platform's maths library.
//! `--libm FILE` writes that library's results for 10,000 inputs, and
//! `--libm-diff A B` counts the results two builds disagree on.
//!
//! `--verdicts OUT [--random N] FILE.pasm...` (chapter 11) damages the
//! programs in the files 10,000 times and makes N random programs (10,000
//! unless given), gives each to the verifier, runs it, and writes every
//! verdict and run to OUT.
//!
//! `--sql FILE` (chapter 13) prints what the statements of a `sql/` case
//! file print, the text its `.expected` file holds once checked by hand.
//! `--vm FILE` (chapter 14) does the same for a `vm/*.pasm` file.
//!
//! `--slt FILE...` (chapter 14) runs sqllogictest files and prints, for
//! each, the statements and queries that gave the file's answer, and why
//! the others failed.
#![forbid(unsafe_code)]

use platodb_conformance::{run_programs, run_sql, run_suite};
use platodb_format::crc32c;
use platodb_format::value::canonical_float;
use std::hint::black_box;
use std::path::Path;
use std::process::ExitCode;

/// The CPU and system this build was compiled for: what may differ
/// between builds, while the transcript may not.
fn build() -> String {
    // std names no OS for WASI (consts::OS is empty there).
    let os = match std::env::consts::OS {
        "" if cfg!(target_os = "wasi") => "wasi",
        "" => "none",
        os => os,
    };
    format!("{}-{os}", std::env::consts::ARCH)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--about"] => {
            about();
            Ok(true)
        }
        ["--libm", out] => libm_write(Path::new(out)).map(|()| true),
        ["--libm-diff", a, b] => {
            libm_diff(Path::new(a), Path::new(b)).map(|()| true)
        }
        ["--verdicts", out, ref files @ ..] => verdicts(out, files),
        ["--sql", file] => std::fs::read_to_string(file)
            .map_err(|e| format!("{file}: {e}"))
            .and_then(|src| run_sql(&src))
            .map(|(out, _, _)| {
                print!("{out}");
                true
            }),
        ["--vm", file] => std::fs::read_to_string(file)
            .map_err(|e| format!("{file}: {e}"))
            .and_then(|src| run_programs(&src))
            .map(|(out, _)| {
                print!("{out}");
                true
            }),
        ["--slt", ref files @ ..] => slt(files),
        _ => suite(&args),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("platodb-conformance: {e}");
            ExitCode::from(2)
        }
    }
}

fn suite(args: &[String]) -> Result<bool, String> {
    let (mut dir, mut transcript) = ("conformance".to_string(), None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--transcript" => transcript = it.next().cloned(),
            s if !s.starts_with("--") => dir = s.to_string(),
            s => return Err(format!("unknown option {s}")),
        }
    }
    let r = run_suite(Path::new(&dir))?;
    println!(
        "platodb-conformance {}: build {}",
        env!("CARGO_PKG_VERSION"),
        build()
    );
    for f in &r.files {
        let verdict = match &f.failure {
            None => "pass".to_string(),
            Some(why) => format!("FAIL: {why}"),
        };
        println!("  {:<20} {:>3} {:<9} {verdict}", f.name, f.cases, f.unit);
    }
    let failed = r.files.iter().filter(|f| f.failure.is_some()).count();
    println!(
        "{} files, {} cases: {}",
        r.files.len(),
        r.cases(),
        if failed == 0 {
            "all pass".to_string()
        } else {
            format!("{failed} files FAIL")
        }
    );
    println!(
        "transcript: {} lines, crc32c {:08x}",
        r.transcript.lines().count(),
        crc32c::checksum(r.transcript.as_bytes())
    );
    if let Some(path) = transcript {
        std::fs::write(&path, &r.transcript)
            .map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(r.passed())
}

fn verdicts(out: &str, files: &[&str]) -> Result<bool, String> {
    let (random, files) = match files {
        ["--random", n, rest @ ..] => (
            n.parse::<usize>().map_err(|_| format!("--random {n}"))?,
            rest,
        ),
        rest => (10_000, rest),
    };
    let mut originals = Vec::new();
    for f in files {
        let src =
            std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
        for text in platodb_conformance::programs(&src) {
            let p =
                platodb_vm::assemble(&text).map_err(|e| format!("{f}: {e}"))?;
            originals.push(p.encode());
        }
    }
    if originals.is_empty() {
        return Err("--verdicts OUT needs program files to damage".into());
    }
    let (d, r, t) =
        platodb_conformance::verdicts::verdicts(&originals, 10_000, random)?;
    println!("build {}", build());
    print!("{}", platodb_conformance::verdicts::report("damaged", &d));
    if random > 0 {
        print!("{}", platodb_conformance::verdicts::report("random", &r));
    }
    println!(
        "verdicts: {} lines, crc32c {:08x}",
        t.lines().count(),
        crc32c::checksum(t.as_bytes())
    );
    std::fs::write(out, &t).map_err(|e| format!("{out}: {e}"))?;
    Ok(true)
}

/// The inputs of the libm comparison: 10,000 numbers in [-10, 10) from
/// SplitMix64, the same on every build.
fn inputs() -> Vec<f64> {
    let mut s = 1;
    (0..10_000)
        .map(|_| {
            let u = platodb_vm::host::splitmix64(&mut s) >> 11;
            u as f64 / (1u64 << 53) as f64 * 20.0 - 10.0
        })
        .collect()
}

const FUNCS: [&str; 6] = ["exp", "sin", "ln", "pow", "cbrt", "sqrt"];

/// Each input through the platform's maths library. black_box keeps the
/// compiler from computing them at build time with its own maths.
fn libm(x: f64) -> [f64; 6] {
    let x = black_box(x);
    let a = x.abs();
    [x.exp(), x.sin(), a.ln(), a.powf(1.7), x.cbrt(), a.sqrt()]
}

fn about() {
    println!("build: {}", build());
    let (a, b) = black_box((f64::INFINITY, f64::INFINITY));
    let nan = a - b;
    println!("inf - inf as the CPU makes it: {:016x}", nan.to_bits());
    println!(
        "the same, made canonical:      {:016x}",
        canonical_float(nan).to_bits()
    );
    let mut crc = [0u32; 6];
    for x in inputs() {
        for (c, y) in crc.iter_mut().zip(libm(x)) {
            *c = crc32c::append(*c, &y.to_bits().to_le_bytes());
        }
    }
    print!("libm on 10000 inputs, crc32c of the result bits:");
    for (name, c) in FUNCS.iter().zip(crc) {
        print!(" {name} {c:08x}");
    }
    println!();
}

fn libm_write(out: &Path) -> Result<(), String> {
    let mut s = String::new();
    for x in inputs() {
        let bits: Vec<String> = libm(x)
            .iter()
            .map(|y| format!("{:016x}", y.to_bits()))
            .collect();
        s.push_str(&bits.join(" "));
        s.push('\n');
    }
    std::fs::write(out, s).map_err(|e| format!("{}: {e}", out.display()))
}

fn libm_diff(a: &Path, b: &Path) -> Result<(), String> {
    let read = |p: &Path| {
        std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
    };
    let (a, b) = (read(a)?, read(b)?);
    let mut differ = [0usize; 6];
    let mut n = 0;
    for (la, lb) in a.lines().zip(b.lines()) {
        n += 1;
        for (i, (x, y)) in la.split(' ').zip(lb.split(' ')).enumerate().take(6)
        {
            if x != y {
                differ[i] += 1;
            }
        }
    }
    print!("of {n} results, different:");
    for (name, d) in FUNCS.iter().zip(differ) {
        print!(" {name} {d}");
    }
    println!();
    Ok(())
}

/// `--slt FILE...`: each file on a new database in memory.
fn slt(files: &[&str]) -> Result<bool, String> {
    if files.is_empty() {
        return Err("--slt needs sqllogictest files".into());
    }
    for f in files {
        let src =
            std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
        let t = platodb_conformance::slt::run(&src)
            .map_err(|e| format!("{f}: {e}"))?;
        let name = Path::new(f)
            .file_name()
            .map_or(f.to_string(), |n| n.to_string_lossy().into_owned());
        println!(
            "{name}: statements {}/{} ok, queries {}/{} ok, {} skipped",
            t.statements_ok, t.statements, t.queries_ok, t.queries, t.skipped
        );
        for (why, (n, sql)) in &t.why {
            // The first record that failed this way, cut to one line.
            let mut first: String =
                sql.split_whitespace().collect::<Vec<_>>().join(" ");
            if first.chars().count() > 60 {
                first = first.chars().take(57).collect::<String>() + "...";
            }
            println!("  {n:>6} {why:<8} first: {first}");
        }
    }
    Ok(true)
}
