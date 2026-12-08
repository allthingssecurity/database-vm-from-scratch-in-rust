//! platodb's conformance suite (spec 14): files of cases, each with the
//! exact output the spec requires. A build conforms when every case
//! gives exactly the expected bytes. The same code runs natively and as
//! wasm32-wasip2 under wasmtime, and each run also writes a transcript
//! of everything the cases produced, so two builds can be compared byte
//! for byte, not only against the expected outputs.
//!
//! Chapter 10 has two kinds of files: vectors (`format/keys.txt`,
//! `format/rows.txt`: values on the left, the bytes on the right) and VM
//! programs (`vm/*.pasm`, with the output in `vm/*.expected`). Chapter 11
//! verifies every program before it runs, and adds `verdicts`: the
//! verifier on thousands of generated programs. Chapter 12 adds
//! `kv/*.kv`: scripts of the library's text form (keyspaces, requests of
//! the key-value front end, programs run and stored), each line with
//! what it must print. Chapter 13 adds `sql/*.sql`: SQL statements, each
//! with what it must print, errors and their carets included.
#![forbid(unsafe_code)]

pub mod corpus;
pub mod verdicts;

pub mod slt;

pub mod sqlgen;

pub mod fuzz;

pub mod sim;

pub mod model;

use platodb_format::key::encode_dir;
use platodb_format::literal::{parse_hex, parse_key_part, parse_value};
use platodb_format::{Value, crc32c, row};
use platodb_store::{MemVfs, Options, Pager, Vfs, wal_path};
use platodb_vm::{Fixed, assemble, run, verify};
use std::path::Path;

/// The host every case sees (spec 14.2): 2026-12-02T00:00:00Z, seed 10,
/// and fuel for 100,000 instructions (chapter 11).
pub const HOST: Fixed = Fixed {
    now: 1_796_169_600_000_000,
    seed: 10,
    fuel: 100_000,
};

/// The host of the suite's runs: `HOST`, and (chapter 14) a sort memory
/// of 4,096 bytes, so that a sorter of a few hundred pairs spills to
/// scratch files (in memory) and the merge is tested on every build.
#[derive(Clone, Copy)]
pub struct SuiteHost(pub Fixed);

/// Sort memory in the suite (spec 14.2).
pub const SORT_MEMORY: u64 = 4096;

impl platodb_vm::Host for SuiteHost {
    fn now(&mut self) -> i64 {
        self.0.now
    }
    fn seed(&mut self) -> u64 {
        self.0.seed
    }
    fn fuel(&mut self) -> u64 {
        self.0.fuel
    }
    fn sort_memory(&mut self) -> u64 {
        SORT_MEMORY
    }
}

/// One file of the suite: how many cases it holds, and the first
/// difference from the expected output if there is one.
pub struct FileResult {
    pub name: String,
    pub cases: usize,
    pub unit: &'static str,
    pub failure: Option<String>,
}

pub struct Report {
    pub files: Vec<FileResult>,
    /// What every case produced, file by file: the bytes two builds must
    /// share.
    pub transcript: String,
}

impl Report {
    pub fn cases(&self) -> usize {
        self.files.iter().map(|f| f.cases).sum()
    }

    pub fn passed(&self) -> bool {
        self.files.iter().all(|f| f.failure.is_none())
    }
}

/// Where the suite's files come from (chapter 20): a folder, natively
/// and under wasmtime, or, in a browser, files fetched into memory.
/// Names are relative to the suite's root, with `/`: `vm/floats.pasm`.
pub trait Files {
    /// The names of the files in folder `dir` that end in `ext`, sorted;
    /// `None` if there is no such folder.
    fn list(&self, dir: &str, ext: &str) -> Option<Vec<String>>;
    fn read(&self, name: &str) -> Result<String, String>;
}

/// The suite in a folder of the file system.
pub struct Folder<'a>(pub &'a Path);

impl Folder<'_> {
    fn path(&self, name: &str) -> std::path::PathBuf {
        name.split('/').fold(self.0.to_path_buf(), |p, c| p.join(c))
    }
}

impl Files for Folder<'_> {
    fn list(&self, dir: &str, ext: &str) -> Option<Vec<String>> {
        let mut names: Vec<String> = std::fs::read_dir(self.path(dir))
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(ext))
            .collect();
        names.sort();
        Some(names)
    }

    fn read(&self, name: &str) -> Result<String, String> {
        read(&self.path(name))
    }
}

/// The suite in memory: file name to text.
impl Files for std::collections::BTreeMap<String, String> {
    fn list(&self, dir: &str, ext: &str) -> Option<Vec<String>> {
        let prefix = format!("{dir}/");
        let names: Vec<String> = self
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter(|n| !n.contains('/') && n.ends_with(ext))
            .map(str::to_string)
            .collect();
        (!names.is_empty()).then_some(names)
    }

    fn read(&self, name: &str) -> Result<String, String> {
        self.get(name)
            .map(|s| s.replace("\r\n", "\n"))
            .ok_or_else(|| format!("{name}: no such file"))
    }
}

/// `name` with its extension changed: `kv/a.kv` to `kv/a.expected`.
fn with_ext(name: &str, ext: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    format!("{stem}.{ext}")
}

/// Runs every case under `root` (the `conformance` folder), in a fixed
/// order: the format vectors, then the VM programs by file name.
pub fn run_suite(root: &Path) -> Result<Report, String> {
    run_suite_in(&Folder(root))
}

/// The same, on files from anywhere (chapter 20: in a browser).
pub fn run_suite_in(files: &dyn Files) -> Result<Report, String> {
    let mut report = Report {
        files: Vec::new(),
        transcript: String::new(),
    };
    for (name, enc) in [
        ("format/keys.txt", Encoding::Key),
        ("format/rows.txt", Encoding::Row),
    ] {
        let src = files.read(name)?;
        let (got, want, cases) = vectors(&src, enc)?;
        add(&mut report, name, cases, "vectors", &got, &want);
    }
    let pasm = files
        .list("vm", ".pasm")
        .ok_or_else(|| "vm: no such folder".to_string())?;
    for file in pasm {
        let name = format!("vm/{file}");
        let src = files.read(&name)?;
        let want = files.read(&with_ext(&name, "expected"))?;
        let (got, left) = run_programs(&src)?;
        let cases = programs(&src).len();
        add(&mut report, &name, cases, "programs", &got, &want);
        // Not part of the expected output (how a writer splits pages is
        // its own choice, spec 4.4.5), but part of the transcript: the
        // files themselves must be the same bytes on every build.
        report.transcript.push_str(&left);
    }
    for file in files.list("kv", ".kv").unwrap_or_default() {
        let name = format!("kv/{file}");
        let src = files.read(&name)?;
        let want = files.read(&with_ext(&name, "expected"))?;
        let asm = files.read(&with_ext(&name, "pasm")).unwrap_or_default();
        let (got, cases, left) = run_script(&src, &asm)?;
        add(&mut report, &name, cases, "commands", &got, &want);
        report.transcript.push_str(&left);
    }
    for file in files.list("sql", ".sql").unwrap_or_default() {
        let name = format!("sql/{file}");
        let src = files.read(&name)?;
        let want = files.read(&with_ext(&name, "expected"))?;
        let (got, cases, left) = run_sql(&src)?;
        add(&mut report, &name, cases, "statements", &got, &want);
        report.transcript.push_str(&left);
    }
    Ok(report)
}

/// The name of the target a build was compiled for, as the suite's
/// first line prints it: `aarch64-macos`, `wasm32-wasi`, and, in a
/// browser (chapter 20), `wasm32-none`: no operating system at all.
pub fn build_name() -> String {
    // std names no OS for WASI (consts::OS is empty there).
    let os = match std::env::consts::OS {
        "" if cfg!(target_os = "wasi") => "wasi",
        "" => "none",
        os => os,
    };
    format!("{}-{os}", std::env::consts::ARCH)
}

/// What the suite's binary prints for a report: one line per file, the
/// total, and the transcript's size and CRC32C. Chapter 20 moves it here
/// so that the browser build prints the same lines.
pub fn summary(r: &Report, build: &str) -> String {
    let mut s = format!(
        "platodb-conformance {}: build {build}\n",
        env!("CARGO_PKG_VERSION")
    );
    for f in &r.files {
        let verdict = match &f.failure {
            None => "pass".to_string(),
            Some(why) => format!("FAIL: {why}"),
        };
        s.push_str(&format!(
            "  {:<20} {:>3} {:<9} {verdict}\n",
            f.name, f.cases, f.unit
        ));
    }
    let failed = r.files.iter().filter(|f| f.failure.is_some()).count();
    s.push_str(&format!(
        "{} files, {} cases: {}\n",
        r.files.len(),
        r.cases(),
        if failed == 0 {
            "all pass".to_string()
        } else {
            format!("{failed} files FAIL")
        }
    ));
    s.push_str(&format!(
        "transcript: {} lines, crc32c {:08x}\n",
        r.transcript.lines().count(),
        crc32c::checksum(r.transcript.as_bytes())
    ));
    s
}

/// Runs a `sql/*.sql` file on one new database in memory (spec 14.2),
/// one statement per line (`--` lines are comments). Each is printed
/// after `> `, then what it printed (result columns, rows, a table made,
/// an EXPLAIN's lines), then, for a program, its counts, or its error
/// with psql's caret lines.
pub fn run_sql(src: &str) -> Result<(String, usize, String), String> {
    run_sql_with(src, false)
}

/// `run_sql`, with every intrinsic run as its reference program in core
/// instructions when `reference` is set (spec 9.1): the rows, changes
/// and errors must not change, only the instructions that raise them.
pub fn run_sql_with(
    src: &str,
    reference: bool,
) -> Result<(String, usize, String), String> {
    run_sql_layout(src, reference, false)
}

/// Chapter 19: the same, every table made with a column copy (and no
/// layout policy to drop it), so that each query the planner can give
/// to a copy reads one.
pub fn run_sql_layout(
    src: &str,
    reference: bool,
    columnar: bool,
) -> Result<(String, usize, String), String> {
    run_sql_on(src, &|db| {
        db.set_reference_intrinsics(reference);
        if columnar {
            db.set_default_columnar(true);
            db.set_layout_policy(false);
        }
    })
}

/// Chapter 23: the same, with `setup` called on the new database before
/// the first statement (to choose the planner's methods).
pub fn run_sql_on(
    src: &str,
    setup: &dyn Fn(&platodb::Database),
) -> Result<(String, usize, String), String> {
    let vfs = MemVfs::new();
    let path = Path::new("case.db");
    let db = platodb::Database::open_with(
        &vfs,
        path,
        Options::default(),
        Box::new(SuiteHost(HOST)),
    )
    .map_err(|e| e.to_string())?;
    setup(&db);
    // One statement per line, so that a statement the lexer rejects (an
    // unterminated string) is a case like any other.
    let stmts: Vec<&str> = src
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("--"))
        .map(|l| l.strip_suffix(';').unwrap_or(l).trim_end())
        .collect();
    let mut out = String::new();
    for text in &stmts {
        out.push_str(&format!("> {text}\n"));
        let mut o = platodb::script::Out::default();
        let r = platodb::script::sql(&db, text, &mut o);
        for l in &o.lines {
            out.push_str(&format!("{l}\n"));
        }
        match r {
            Ok(()) => {
                if let Some(s) = o.stats {
                    out.push_str(&format!(
                        "{}, {}\n",
                        count(s.rows, "row"),
                        count(s.changes, "change")
                    ));
                }
            }
            Err(e) => {
                out.push_str(&format!("{e}\n"));
                if let Some(c) = e.caret(text) {
                    out.push_str(&format!("{c}\n"));
                }
            }
        }
    }
    db.close().map_err(|e| e.to_string())?;
    Ok((out, stmts.len(), file_lines(&vfs, path)?))
}

/// The lines of a script that are commands: not empty, not comments.
fn commands(src: &str) -> impl Iterator<Item = &str> {
    src.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// Runs a `kv/*.kv` script on one new database in memory (spec 14.2):
/// each command is printed after `> `, then what it printed, then, for a
/// run, its counts, or its error. Programs that `run` and `store` name
/// come from the `.pasm` file beside the script.
fn run_script(src: &str, asm: &str) -> Result<(String, usize, String), String> {
    let vfs = MemVfs::new();
    let path = Path::new("case.db");
    let db = platodb::Database::open_with(
        &vfs,
        path,
        Options::default(),
        Box::new(SuiteHost(HOST)),
    )
    .map_err(|e| e.to_string())?;
    let progs = programs(asm);
    let source = |name: &str| {
        let head = format!(".program {name}\n");
        progs.iter().find(|p| p.starts_with(&head)).cloned()
    };
    let (mut out, mut n) = (String::new(), 0);
    for line in commands(src) {
        n += 1;
        out.push_str(&format!("> {line}\n"));
        let words = platodb::kv::words(line);
        match platodb::script::command(&db, &words, &source) {
            Ok(o) => {
                for l in o.lines {
                    out.push_str(&format!("{l}\n"));
                }
                if let Some(s) = o.stats {
                    out.push_str(&format!(
                        "{}, {}\n",
                        count(s.rows, "row"),
                        count(s.changes, "change")
                    ));
                }
            }
            Err(e) => out.push_str(&format!("{e}\n")),
        }
    }
    db.close().map_err(|e| e.to_string())?;
    Ok((out, n, file_lines(&vfs, path)?))
}

/// The length and CRC32C of a case's database file and WAL: not expected
/// output, but part of the transcript (spec 14.6).
fn file_lines(vfs: &MemVfs, path: &Path) -> Result<String, String> {
    let mut files = String::new();
    for p in [path.to_path_buf(), wal_path(path)] {
        let Ok(f) = vfs.open(&p, false) else {
            files.push_str(&format!("file {}: none\n", p.display()));
            continue;
        };
        let mut b = vec![0u8; f.size().map_err(|e| e.to_string())? as usize];
        f.read_at(&mut b, 0).map_err(|e| e.to_string())?;
        files.push_str(&format!(
            "file {}: {} bytes, crc32c {:08x}\n",
            p.display(),
            b.len(),
            crc32c::checksum(&b)
        ));
    }
    Ok(files)
}

fn read(path: &Path) -> Result<String, String> {
    let s = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // Expected outputs are LF (.gitattributes); a checkout that turned
    // them into CR LF still compares equal.
    Ok(s.replace("\r\n", "\n"))
}

fn add(
    r: &mut Report,
    name: &str,
    cases: usize,
    unit: &'static str,
    got: &str,
    want: &str,
) {
    let failure = first_difference(got, want);
    r.transcript.push_str(&format!("## {name}\n{got}"));
    r.files.push(FileResult {
        name: name.to_string(),
        cases,
        unit,
        failure,
    });
}

/// The first line where `got` and `want` differ, both shown.
fn first_difference(got: &str, want: &str) -> Option<String> {
    if got == want {
        return None;
    }
    let (mut g, mut w) = (got.lines(), want.lines());
    for n in 1.. {
        match (g.next(), w.next()) {
            (Some(a), Some(b)) if a == b => {}
            (a, b) => {
                let (a, b) = (a.unwrap_or("(end)"), b.unwrap_or("(end)"));
                return Some(format!("line {n}: got {a}, want {b}"));
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
enum Encoding {
    Key,
    Row,
}

/// A vector file: `literals => hex` per line. The output repeats each
/// line with the bytes this build encodes, so it equals the file's case
/// lines exactly when every encoding is right.
fn vectors(
    src: &str,
    enc: Encoding,
) -> Result<(String, String, usize), String> {
    let (mut got, mut want, mut n) = (String::new(), String::new(), 0);
    for line in src.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (lhs, rhs) = line
            .split_once("=>")
            .ok_or_else(|| format!("not a vector: {line}"))?;
        let lhs = lhs.trim();
        let bytes = match enc {
            Encoding::Key => {
                let parts = lhs
                    .split_whitespace()
                    .map(parse_key_part)
                    .collect::<Result<Vec<_>, _>>()?;
                encode_dir(&parts)
            }
            Encoding::Row => {
                let values = row_values(lhs)?;
                let bytes = row::encode(&values);
                // A row must also read back into the bytes it came from.
                let back = row::decode(&bytes).map_err(|e| e.to_string())?;
                if row::encode(&back) != bytes {
                    return Err(format!("row does not read back: {line}"));
                }
                bytes
            }
        };
        let want_bytes =
            parse_hex(rhs).ok_or_else(|| format!("bad hex: {line}"))?;
        got.push_str(&format!("{lhs} => {}\n", spaced(&bytes)));
        want.push_str(&format!("{lhs} => {}\n", spaced(&want_bytes)));
        n += 1;
    }
    Ok((got, want, n))
}

/// A row's values, written as literals between parentheses:
/// `(1, 'a', NULL)`. Text literals may hold commas, so split with care.
fn row_values(s: &str) -> Result<Vec<Value>, String> {
    let body = s
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .ok_or_else(|| format!("a row is (v, ...): {s}"))?;
    let mut out = Vec::new();
    let (mut part, mut quoted) = (String::new(), false);
    for c in body.chars() {
        match c {
            '\'' => {
                quoted = !quoted;
                part.push(c);
            }
            ',' if !quoted => {
                out.push(parse_value(part.trim())?);
                part.clear();
            }
            c => part.push(c),
        }
    }
    if !part.trim().is_empty() {
        out.push(parse_value(part.trim())?);
    }
    Ok(out)
}

fn spaced(b: &[u8]) -> String {
    let h: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    h.join(" ")
}

fn count(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// The text of `src` split at each `.program` line.
pub fn programs(src: &str) -> Vec<String> {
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

/// Runs the programs of one file in order on one new database in memory.
/// Returns what they printed, and a line about each file they left.
pub fn run_programs(src: &str) -> Result<(String, String), String> {
    run_programs_with(src, false)
}

/// `run_programs`, with every intrinsic replaced by its reference
/// program when `reference` is set (spec 9.1, chapter 17).
pub fn run_programs_with(
    src: &str,
    reference: bool,
) -> Result<(String, String), String> {
    let vfs = MemVfs::new();
    let path = Path::new("case.db");
    let e = |e: platodb_store::StoreError| e.to_string();
    Pager::create(&vfs, path, Options::default())
        .and_then(|p| p.close())
        .map_err(e)?;
    let mut out = String::new();
    for text in programs(src) {
        let mut p = assemble(&text).map_err(|e| format!("{e}\n{text}"))?;
        if reference {
            p = platodb_vm::intrinsic::expand(&p);
        }
        out.push_str(&format!("== {}\n", p.name));
        let mut pager =
            Pager::open(&vfs, path, Options::default()).map_err(e)?;
        let mut emit = |row: &[Value]| {
            let s: Vec<String> = row.iter().map(|v| v.to_string()).collect();
            out.push_str(&format!("({})\n", s.join(", ")));
        };
        let mut host = SuiteHost(HOST);
        // Every program is verified before it runs (spec 10.1); one the
        // verifier rejects prints why, and does not run.
        match verify(&p) {
            Err(rejected) => out.push_str(&format!("{rejected}\n")),
            Ok(v) => {
                match run(&v, &mut pager, &[], &mut host, false, &mut emit) {
                    Ok(s) => {
                        out.push_str(&format!(
                            "{}, {}",
                            count(s.rows, "row"),
                            count(s.changes, "change")
                        ));
                        // Chapter 14: a sort that spilled says so.
                        if s.sort_runs > 0 {
                            out.push_str(&format!(
                                ", {} sorted in {}",
                                count(s.sorted, "pair"),
                                count(s.sort_runs, "run")
                            ));
                        }
                        // Chapter 17: the edges `expand` copied.
                        if s.edges > 0 {
                            out.push_str(&format!(
                                ", {} expanded",
                                count(s.edges, "edge")
                            ));
                        }
                        // Chapter 23: group tables and top-N sorters.
                        if s.groups_made > 0 {
                            out.push_str(&format!(
                                ", {} into {}",
                                count(s.grouped, "row"),
                                count(s.groups_made, "group")
                            ));
                        }
                        if s.sort_dropped > 0 {
                            out.push_str(&format!(
                                ", {} dropped by a top-N sorter",
                                count(s.sort_dropped, "pair")
                            ));
                        }
                        // Chapter 15: so does a hash table that split.
                        if s.hash_batches > 1 {
                            out.push_str(&format!(
                                ", {} hashed in {} batches",
                                count(s.hashed, "pair"),
                                s.hash_batches
                            ));
                        }
                        out.push('\n');
                    }
                    Err(err) => out.push_str(&format!("{err}\n")),
                }
            }
        }
        pager.close().map_err(e)?;
    }
    let files = file_lines(&vfs, path)?;
    Ok((out, files))
}
