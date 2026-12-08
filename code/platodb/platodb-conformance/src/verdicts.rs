//! The verifier on programs nobody wrote by hand (chapter 11): chapter
//! 9's 10,000 damaged programs and 10,000 random ones. For each program
//! that loads, the verdict; for each, a run on a small database. A
//! rejected program runs with chapter 9's run-time checks, to see what
//! the run would have done; a verified one runs both ways, and the two
//! runs must give the same rows, changes, error and instruction count,
//! or the verifier proved something false. Everything goes into a
//! transcript, so the native and the WebAssembly builds can be compared
//! byte for byte, verdict by verdict.

use crate::corpus::{Rng, damaged, random_program};
use platodb_format::{Value, key, row};
use platodb_store::{BTree, MemVfs, Options, Pager};
use platodb_vm::program::Type;
use platodb_vm::{Fixed, Program, run, run_unverified, verify};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

/// The host of every run here: the suite's, with fuel for 10,000
/// instructions.
const HOST: Fixed = Fixed {
    fuel: 10_000,
    ..crate::HOST
};

/// Counts for one corpus, printed as the experiment's report.
#[derive(Default)]
pub struct Tally {
    pub programs: usize,
    pub loaded: usize,
    pub verified: usize,
    /// Rejections by SQLSTATE.
    pub rejected: BTreeMap<&'static str, usize>,
    /// What a rejected program did when run unverified.
    pub unverified: BTreeMap<&'static str, usize>,
    /// Verified programs whose two runs agreed in everything.
    pub same: usize,
    /// Verified programs with a static bound, and the most steps any of
    /// them took against its bound.
    pub bounded: usize,
    /// Checks made by the runs of verified programs: unverified, verified,
    /// and of the verified ones, the fuel's.
    pub checks: (u64, u64, u64),
    pub steps: u64,
    /// Loaded programs with chapter 11's new instruction, `loop`.
    pub with_loop: usize,
}

/// A database of keys 1 to 20, each with a row (n, 'row n').
fn database(vfs: &MemVfs) -> Result<Pager, String> {
    let e = |e: platodb_store::StoreError| e.to_string();
    let path = Path::new("v.db");
    let mut p = Pager::create(vfs, path, Options::default()).map_err(e)?;
    p.begin_write().map_err(e)?;
    let t = BTree::create(&p).map_err(e)?;
    p.update_header(|h| h.kv_root = t.root());
    for n in 1..=20 {
        let k = key::encode(&[Value::Int(n)]);
        let v = row::encode(&[Value::Int(n), Value::Text(format!("row {n}"))]);
        t.put(&k, &v).map_err(e)?;
    }
    p.commit().map_err(e)?;
    Ok(p)
}

/// Arguments for a program's parameters: one fixed value per type.
fn arguments(p: &Program) -> Vec<Value> {
    p.regs
        .iter()
        .filter(|r| r.param)
        .map(|r| match r.ty {
            Type::Bool => Value::Bool(true),
            Type::Int => Value::Int(3),
            Type::Float => Value::Float(0.5),
            Type::Text => Value::Text("row 3".into()),
            Type::Bytes => Value::Bytes(key::encode(&[Value::Int(3)])),
            Type::Timestamp => Value::Timestamp(crate::HOST.now),
            Type::Json => Value::Json(
                platodb_format::json::parse(r#"{"n": 3}"#).expect("valid json"),
            ),
        })
        .collect()
}

/// One run: its rows, then its counts or its error. Checks counted
/// apart, since they are what differs between the two ways of running.
fn outcome(
    p: &Program,
    verified: bool,
) -> Result<(String, u64, (u64, u64)), String> {
    let vfs = MemVfs::new();
    let mut pager = database(&vfs)?;
    let mut text = String::new();
    let mut emit = |r: &[Value]| {
        let s: Vec<String> = r.iter().map(|v| v.to_string()).collect();
        let _ = writeln!(text, "    ({})", s.join(", "));
    };
    let args = arguments(p);
    let mut host = HOST;
    let r = if verified {
        let v = verify(p).map_err(|e| e.to_string())?;
        run(&v, &mut pager, &args, &mut host, false, &mut emit)
    } else {
        run_unverified(p, &mut pager, &args, &mut host, false, &mut emit)
    };
    let (line, steps, checks) = match r {
        Ok(s) => (
            format!(
                "{} rows, {} changes, {} steps",
                s.rows, s.changes, s.steps
            ),
            s.steps,
            (s.checks, s.fuel_checks),
        ),
        Err(e) => (e.to_string(), 0, (0, 0)),
    };
    pager.close().map_err(|e| e.to_string())?;
    let _ = writeln!(text, "    {line}");
    Ok((text, steps, checks))
}

/// The verdict on one loaded program, its runs, and their tally.
fn judge(
    p: &Program,
    label: &str,
    t: &mut Tally,
    out: &mut String,
) -> Result<(), String> {
    t.loaded += 1;
    if p.code.iter().any(|i| i.op == platodb_vm::Op::Loop) {
        t.with_loop += 1;
    }
    let (checked, steps, c_checks) = outcome(p, false)?;
    match verify(p) {
        Err(rej) => {
            *t.rejected.entry(rej.code).or_default() += 1;
            let _ = writeln!(out, "{label}: {rej}");
            let what = match checked.lines().last().unwrap_or("") {
                l if l
                    .trim_start()
                    .starts_with(&format!("error {}", rej.code)) =>
                {
                    "failed with the code the verifier named"
                }
                l if l.contains("used up its fuel") => "ran out of fuel",
                l if l.trim_start().starts_with("error") => {
                    "failed with another error"
                }
                _ => "ran without an error",
            };
            *t.unverified.entry(what).or_default() += 1;
            let _ = write!(out, "  unverified:\n{checked}");
        }
        Ok(v) => {
            t.verified += 1;
            let bound = v.bound();
            let _ = writeln!(out, "{label}: verified, bound {bound:?}");
            let (fast, _, v_checks) = outcome(p, true)?;
            if fast != checked {
                return Err(format!(
                    "{label}: the verified run differs\n{checked}{fast}"
                ));
            }
            t.same += 1;
            t.checks.0 += c_checks.0;
            t.checks.1 += v_checks.0;
            t.checks.2 += v_checks.1;
            t.steps += steps;
            if let Some(b) = bound {
                t.bounded += 1;
                if steps > b {
                    return Err(format!("{label}: {steps} steps, bound {b}"));
                }
            }
            let _ = write!(out, "{checked}");
        }
    }
    Ok(())
}

/// `n` damaged copies of `originals` (chapter 9's seed 11), then
/// `random` random programs (seed 9). Returns the two tallies and the transcript.
pub fn verdicts(
    originals: &[Vec<u8>],
    n: usize,
    random: usize,
) -> Result<(Tally, Tally, String), String> {
    let mut out = String::new();
    let mut d = Tally::default();
    for (i, [_, file]) in damaged(originals, n, 11).iter().enumerate() {
        d.programs += 1;
        if let Ok(p) = Program::decode(file) {
            judge(&p, &format!("damaged {i}"), &mut d, &mut out)?;
        }
    }
    let mut r = Tally::default();
    let mut rng = Rng(9);
    for i in 0..random {
        r.programs += 1;
        let p = random_program(&mut rng);
        let label = format!("random {i}");
        // Rejected random programs: the verdict only.
        match verify(&p) {
            Err(rej) => {
                r.loaded += 1;
                *r.rejected.entry(rej.code).or_default() += 1;
                let _ = writeln!(out, "{label}: {rej}");
            }
            Ok(_) => judge(&p, &label, &mut r, &mut out)?,
        }
    }
    Ok((d, r, out))
}

/// The report of one tally, a few lines for people.
pub fn report(name: &str, t: &Tally) -> String {
    let mut s = format!(
        "{name}: {} programs, {} load; the verifier rejects {}, verifies {}\n",
        t.programs,
        t.loaded,
        t.loaded - t.verified,
        t.verified
    );
    if t.with_loop > 0 {
        let _ =
            writeln!(s, "  {} of them contain a loop instruction", t.with_loop);
    }
    let codes: Vec<String> =
        t.rejected.iter().map(|(c, n)| format!("{c} {n}")).collect();
    let _ = writeln!(s, "  rejected, by code: {}", codes.join(", "));
    if !t.unverified.is_empty() {
        let _ = writeln!(s, "  the rejected ones, run without the verifier:");
        for (what, n) in &t.unverified {
            let _ = writeln!(s, "    {n:>5}  {what}");
        }
    }
    let _ = writeln!(
        s,
        "  verified ones run both ways: {} of {} the same, {} with a \
         static bound, all within it",
        t.same, t.verified, t.bounded
    );
    let _ = writeln!(
        s,
        "  their {} steps made {} checks unverified, {} verified ({} of \
         the fuel)",
        t.steps, t.checks.0, t.checks.1, t.checks.2
    );
    s
}

/// Chapter 24: one program judged as `--verdicts` judges each, for the
/// fuzzer: run without the verifier, then, if it verifies, with it. An
/// error means the verifier proved something false (the two runs differ
/// or a run took more steps than the bound). A panic anywhere is a bug.
pub fn judge_one(p: &Program) -> Result<(), String> {
    judge(p, "fuzz", &mut Tally::default(), &mut String::new())
}
