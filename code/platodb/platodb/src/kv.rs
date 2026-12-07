//! The key-value front end (chapter 12): the smallest language that
//! compiles to platodb bytecode. A request (`KvOp`) names a keyspace and
//! what to do there; `compile` turns it, with the keyspace's schema from
//! the catalog, into a program that the VM verifies and runs like any
//! other. There is nothing to plan: each request has one program.
//!
//! Requests come from two places that must agree: the Rust builder
//! (`Kv::get("sessions")`) and the text form the command line and the
//! conformance suite use (`get sessions 'Qa...'`). Both produce the same
//! `KvOp`, so both run the same bytes.
//!
//! The values themselves are not part of the request: they are the
//! program's parameters, bound before each run, as `?` is in SQLite.

use crate::Error;
use platodb_format::Value;
use platodb_format::literal::parse_value;
use platodb_format::row;
use platodb_vm::op::{Instr, Op};
use platodb_vm::program::{CursorDecl, Mode, Program, RegDecl, Type};

/// The types of a keyspace's key parts and value columns: its schema,
/// kept in the catalog as type names (`'text'`, `'int timestamp'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schema {
    pub key: Vec<Type>,
    pub value: Vec<Type>,
}

fn types(s: &str) -> Result<Vec<Type>, String> {
    s.split([' ', ','])
        .filter(|t| !t.is_empty())
        .map(|t| Type::from_name(t).ok_or_else(|| format!("no type {t}")))
        .collect()
}

fn names(ts: &[Type]) -> String {
    let n: Vec<&str> = ts.iter().map(|t| t.name()).collect();
    n.join(" ")
}

impl Schema {
    /// From type names separated by spaces or commas. A key has at least
    /// one part; a value may have no column (a set of keys).
    pub fn parse(key: &str, value: &str) -> Result<Schema, String> {
        let s = Schema {
            key: types(key)?,
            value: types(value)?,
        };
        if s.key.is_empty() {
            return Err("a key has at least one part".into());
        }
        Ok(s)
    }

    pub fn key_text(&self) -> String {
        names(&self.key)
    }

    pub fn value_text(&self) -> String {
        names(&self.value)
    }
}

/// Where a scan starts, and when it stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Every key, from the first.
    All,
    /// The keys whose first N parts equal N given values.
    Prefix(usize),
    /// Every key from the first one >= the N given values, to the end.
    From(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    pub keyspace: String,
    pub start: Start,
    pub limit: Option<u32>,
}

/// One request of the KV front end: its internal form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KvOp {
    /// The value under a key: one row of the value's columns, or none.
    Get { keyspace: String },
    /// Stores a value under a key, replacing any value there.
    Put { keyspace: String },
    /// Removes a key, if it is there.
    Delete { keyspace: String },
    /// Keys and values in key order: one row per key, its parts then
    /// its value's columns.
    Scan(Scan),
    /// Puts and deletes that happen together or not at all: one
    /// program, one transaction (LevelDB's WriteBatch).
    Batch(Vec<KvOp>),
}

/// The builder: requests from Rust code.
pub struct Kv;

impl Kv {
    pub fn get(keyspace: &str) -> KvOp {
        KvOp::Get {
            keyspace: keyspace.into(),
        }
    }

    pub fn put(keyspace: &str) -> KvOp {
        KvOp::Put {
            keyspace: keyspace.into(),
        }
    }

    pub fn delete(keyspace: &str) -> KvOp {
        KvOp::Delete {
            keyspace: keyspace.into(),
        }
    }

    pub fn scan(keyspace: &str) -> Scan {
        Scan {
            keyspace: keyspace.into(),
            start: Start::All,
            limit: None,
        }
    }

    pub fn batch() -> Batch {
        Batch(Vec::new())
    }
}

impl Scan {
    /// Only keys whose first `n` parts equal the first `n` arguments.
    pub fn prefix(mut self, n: usize) -> Scan {
        self.start = Start::Prefix(n);
        self
    }

    /// From the first key >= the first `n` arguments, to the end.
    pub fn from(mut self, n: usize) -> Scan {
        self.start = Start::From(n);
        self
    }

    /// At most `n` rows.
    pub fn limit(mut self, n: u32) -> Scan {
        self.limit = Some(n);
        self
    }
}

impl From<Scan> for KvOp {
    fn from(s: Scan) -> KvOp {
        KvOp::Scan(s)
    }
}

/// Puts and deletes collected into one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch(pub Vec<KvOp>);

impl Batch {
    pub fn put(mut self, keyspace: &str) -> Batch {
        self.0.push(Kv::put(keyspace));
        self
    }

    pub fn delete(mut self, keyspace: &str) -> Batch {
        self.0.push(Kv::delete(keyspace));
        self
    }
}

impl From<Batch> for KvOp {
    fn from(b: Batch) -> KvOp {
        KvOp::Batch(b.0)
    }
}

impl KvOp {
    /// The keyspaces the request reads or writes, in first-use order.
    pub fn keyspaces(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        let all: Vec<&str> = match self {
            KvOp::Get { keyspace }
            | KvOp::Put { keyspace }
            | KvOp::Delete { keyspace } => vec![keyspace],
            KvOp::Scan(s) => vec![&s.keyspace],
            KvOp::Batch(ops) => ops.iter().flat_map(KvOp::keyspaces).collect(),
        };
        for k in all {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        out
    }
}

/// A program under construction: registers, constants and cursors are
/// added as the code needs them.
struct Gen {
    p: Program,
}

impl Gen {
    fn new(name: String) -> Gen {
        Gen {
            p: Program {
                name,
                consts: Vec::new(),
                regs: Vec::new(),
                cursors: Vec::new(),
                code: Vec::new(),
                results: Vec::new(),
            },
        }
    }

    /// Registers for `tys`, side by side; the first one's number.
    fn regs(&mut self, tys: &[Type], param: bool) -> u32 {
        let first = self.p.regs.len() as u32;
        for &ty in tys {
            self.p.regs.push(RegDecl { ty, param });
        }
        first
    }

    fn reg(&mut self, ty: Type) -> u32 {
        self.regs(&[ty], false)
    }

    fn cursor(&mut self, keyspace: &str, mode: Mode) -> u32 {
        let c = self.p.cursors.len() as u32;
        self.p.cursors.push(CursorDecl {
            keyspace: keyspace.into(),
            mode,
        });
        c
    }

    fn constant(&mut self, v: Value) -> u32 {
        self.p.consts.push(v);
        self.p.consts.len() as u32 - 1
    }

    /// Appends an instruction; returns its index, for a later `patch`.
    fn op(&mut self, op: Op, a: [u32; 3]) -> usize {
        self.p.code.push(Instr { op, a });
        self.p.code.len() - 1
    }

    fn here(&self) -> u32 {
        self.p.code.len() as u32
    }

    /// Sets a jump target that was not known when the jump was written.
    fn patch(&mut self, at: usize, slot: usize, target: u32) {
        self.p.code[at].a[slot] = target;
    }
}

const READ: u32 = 0;
const WRITE: u32 = 1;

/// Compiles a request. `schema` answers, for each keyspace the request
/// names, its schema from the catalog.
pub fn compile(
    op: &KvOp,
    schema: &mut dyn FnMut(&str) -> Result<Schema, Error>,
) -> Result<Program, Error> {
    let p = match op {
        KvOp::Get { keyspace } => get(keyspace, &schema(keyspace)?),
        KvOp::Scan(s) => scan(s, &schema(&s.keyspace)?)?,
        KvOp::Put { keyspace } | KvOp::Delete { keyspace } => {
            let s = schema(keyspace)?;
            writes(&format!("{}.{keyspace}", verb(op)), &[(op, &s)])?
        }
        KvOp::Batch(ops) => {
            let mut parts = Vec::new();
            for o in ops {
                match o {
                    KvOp::Put { keyspace } | KvOp::Delete { keyspace } => {
                        parts.push((o, schema(keyspace)?))
                    }
                    _ => {
                        return Err(Error::Usage(
                            "a batch holds only puts and deletes".into(),
                        ));
                    }
                }
            }
            let parts: Vec<(&KvOp, &Schema)> =
                parts.iter().map(|(o, s)| (*o, s)).collect();
            writes(&format!("batch.{}", ops.len()), &parts)?
        }
    };
    Ok(p)
}

fn verb(op: &KvOp) -> &'static str {
    match op {
        KvOp::Get { .. } => "get",
        KvOp::Put { .. } => "put",
        KvOp::Delete { .. } => "del",
        KvOp::Scan(_) => "scan",
        KvOp::Batch(_) => "batch",
    }
}

/// `get`: seek the key; if it is there, emit its value's columns (or,
/// for a keyspace without value columns, the key's parts).
fn get(ks: &str, s: &Schema) -> Program {
    let mut g = Gen::new(format!("get.{ks}"));
    let n = s.key.len() as u32;
    let key = g.regs(&s.key, true);
    let k = g.reg(Type::Bytes);
    let row = g.reg(Type::Bytes);
    let vals = g.regs(&s.value, false);
    let c = g.cursor(ks, Mode::Read);
    g.op(Op::Begin, [READ, 0, 0]);
    g.op(Op::Open, [c, 0, 0]);
    g.op(Op::MakeKey, [k, key, n]);
    let seek = g.op(Op::SeekEq, [c, k, 0]);
    if s.value.is_empty() {
        g.op(Op::Emit, [key, n, 0]);
    } else {
        g.op(Op::Value, [row, c, 0]);
        for i in 0..s.value.len() as u32 {
            g.op(Op::Column, [vals + i, row, i]);
        }
        g.op(Op::Emit, [vals, s.value.len() as u32, 0]);
    }
    let done = g.here();
    g.patch(seek, 2, done);
    g.op(Op::Halt, [0; 3]);
    g.p
}

/// `put`, `del` and batches of them: one write transaction, one cursor
/// per keyspace, and per request a key (and a row) and the write.
fn writes(name: &str, ops: &[(&KvOp, &Schema)]) -> Result<Program, Error> {
    let mut g = Gen::new(name.into());
    // The parameters first, request by request: key parts, then the
    // value's columns for a put.
    let mut args = Vec::new();
    for (op, s) in ops {
        let key = g.regs(&s.key, true);
        let val = match op {
            KvOp::Put { .. } if !s.value.is_empty() => {
                Some(g.regs(&s.value, true))
            }
            _ => None,
        };
        args.push((key, val));
    }
    let k = g.reg(Type::Bytes);
    let row = g.reg(Type::Bytes);
    let empty = ops
        .iter()
        .any(|(op, s)| matches!(op, KvOp::Put { .. }) && s.value.is_empty())
        .then(|| g.constant(Value::Bytes(row::encode(&[]))));
    let mut cursors: Vec<(String, u32)> = Vec::new();
    for (op, _) in ops {
        for ks in op.keyspaces() {
            if !cursors.iter().any(|(n, _)| n == ks) {
                let c = g.cursor(ks, Mode::Write);
                cursors.push((ks.to_string(), c));
            }
        }
    }
    g.op(Op::Begin, [WRITE, 0, 0]);
    for &(_, c) in &cursors {
        g.op(Op::Open, [c, 0, 0]);
    }
    for ((op, s), (key, val)) in ops.iter().zip(args) {
        let ks = op.keyspaces()[0];
        let c = cursors.iter().find(|(n, _)| n == ks).map(|x| x.1);
        let c = c.expect("every keyspace has a cursor");
        g.op(Op::MakeKey, [k, key, s.key.len() as u32]);
        match (op, val, empty) {
            (KvOp::Put { .. }, Some(v), _) => {
                g.op(Op::MakeRow, [row, v, s.value.len() as u32]);
                g.op(Op::Put, [c, k, row]);
            }
            (KvOp::Put { .. }, None, Some(e)) => {
                g.op(Op::Load, [row, e, 0]);
                g.op(Op::Put, [c, k, row]);
            }
            _ => {
                g.op(Op::Delete, [c, k, 0]);
            }
        }
    }
    g.op(Op::Halt, [0; 3]);
    Ok(g.p)
}

/// `scan`: position the cursor, then per key: stop if the prefix
/// changed, read the key's parts and the value's columns, emit them, and
/// step. With a limit, the step back is a counted `loop` (chapter 11),
/// so the verifier can bound the whole run.
fn scan(sc: &Scan, s: &Schema) -> Result<Program, Error> {
    let ks = &sc.keyspace;
    let given = match sc.start {
        Start::All => 0,
        Start::Prefix(n) | Start::From(n) => n,
    };
    if given == 0 && sc.start != Start::All || given > s.key.len() {
        let most = match s.key.len() {
            1 => "1 key value".to_string(),
            n => format!("1 to {n} key values"),
        };
        return Err(Error::Usage(format!(
            "a scan of {ks} with prefix or from takes {most}"
        )));
    }
    if sc.limit == Some(0) {
        return Err(Error::Usage("a limit is at least 1".into()));
    }
    let mut g = Gen::new(format!("scan.{ks}"));
    let n = given as u32;
    let args = g.regs(&s.key[..given], true);
    let start = g.reg(Type::Bytes);
    let k = g.reg(Type::Bytes);
    let row = g.reg(Type::Bytes);
    let parts = g.regs(&s.key, false);
    let vals = g.regs(&s.value, false);
    let width = (s.key.len() + s.value.len()) as u32;
    let test = g.reg(Type::Bool);
    let count = sc.limit.map(|_| g.reg(Type::Int));
    let max = sc.limit.map(|l| g.constant(Value::Int(l as i64 - 1)));
    let c = g.cursor(ks, Mode::Read);
    g.op(Op::Begin, [READ, 0, 0]);
    g.op(Op::Open, [c, 0, 0]);
    if let (Some(r), Some(m)) = (count, max) {
        g.op(Op::Load, [r, m, 0]);
    }
    let first = if given == 0 {
        g.op(Op::First, [c, 0, 0])
    } else {
        g.op(Op::MakeKey, [start, args, n]);
        g.op(Op::SeekGe, [c, start, 0])
    };
    let top = g.here();
    g.op(Op::Key, [k, c, 0]);
    for i in 0..s.key.len() as u32 {
        g.op(Op::KeyColumn, [parts + i, k, i]);
    }
    let mut exits = vec![first];
    if let Start::Prefix(_) = sc.start {
        for i in 0..n {
            g.op(Op::IsDistinct, [test, parts + i, args + i]);
            exits.push(g.op(Op::JumpIf, [test, 0, 0]));
        }
    }
    if !s.value.is_empty() {
        g.op(Op::Value, [row, c, 0]);
        for i in 0..s.value.len() as u32 {
            g.op(Op::Column, [vals + i, row, i]);
        }
    }
    g.op(Op::Emit, [parts, width, 0]);
    match count {
        None => {
            g.op(Op::Next, [c, top, 0]);
        }
        Some(r) => {
            let next = g.op(Op::Next, [c, 0, 0]);
            exits.push(g.op(Op::Jump, [0, 0, 0]));
            let back = g.here();
            g.patch(next, 1, back);
            g.op(Op::Loop, [r, top, 0]);
        }
    }
    let done = g.here();
    for at in exits {
        let slot = match g.p.code[at].op {
            Op::Jump => 0,
            Op::JumpIf | Op::First => 1,
            _ => 2,
        };
        g.patch(at, slot, done);
    }
    g.op(Op::Halt, [0; 3]);
    Ok(g.p)
}

/// The words of a line, split at spaces outside quotes: `'a b'` and
/// `x'00 ff'` stay one word, as the shell would keep them.
pub fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut w, mut quoted) = (String::new(), false);
    for ch in line.chars() {
        match ch {
            '\'' => {
                quoted = !quoted;
                w.push(ch);
            }
            c if c.is_whitespace() && !quoted => {
                if !w.is_empty() {
                    out.push(std::mem::take(&mut w));
                }
            }
            c => w.push(c),
        }
    }
    if !w.is_empty() {
        out.push(w);
    }
    out
}

fn literals(ws: &[String]) -> Result<Vec<Value>, Error> {
    ws.iter()
        .map(|w| parse_value(w).map_err(Error::Usage))
        .collect()
}

/// The text form: `get KS KEY...`, `put KS KEY... VALUE...`, `del KS
/// KEY...`, `scan KS [prefix V... | from V...] [limit N]`, and `batch
/// OP ; OP ...` of puts and deletes. Returns the request and its
/// arguments, in parameter order.
pub fn parse(ws: &[String]) -> Result<(KvOp, Vec<Value>), Error> {
    let usage = |m: &str| Error::Usage(m.to_string());
    let [verb, ks, rest @ ..] = ws else {
        return Err(usage("a request is: get|put|del|scan KEYSPACE ..."));
    };
    match verb.as_str() {
        "get" => Ok((Kv::get(ks), literals(rest)?)),
        "put" => Ok((Kv::put(ks), literals(rest)?)),
        "del" => Ok((Kv::delete(ks), literals(rest)?)),
        "scan" => {
            let mut sc = Kv::scan(ks);
            let (vals, limit) = match rest.iter().position(|w| w == "limit") {
                Some(i) if i + 2 == rest.len() => {
                    let n: u32 =
                        rest[i + 1].parse().map_err(|_| usage("limit N"))?;
                    (&rest[..i], Some(n))
                }
                Some(_) => return Err(usage("limit N comes last")),
                None => (rest, None),
            };
            if let Some(n) = limit {
                sc = sc.limit(n);
            }
            let args = match vals {
                [] => Vec::new(),
                [how, vs @ ..] if how == "prefix" => {
                    sc = sc.prefix(vs.len());
                    literals(vs)?
                }
                [how, vs @ ..] if how == "from" => {
                    sc = sc.from(vs.len());
                    literals(vs)?
                }
                _ => return Err(usage("scan KS [prefix V...|from V...]")),
            };
            Ok((sc.into(), args))
        }
        "batch" => {
            let mut ops = Vec::new();
            let mut args = Vec::new();
            for part in ws[1..].split(|w| w == ";") {
                match parse(part)? {
                    (op @ (KvOp::Put { .. } | KvOp::Delete { .. }), a) => {
                        ops.push(op);
                        args.extend(a);
                    }
                    _ => return Err(usage("a batch holds puts and deletes")),
                }
            }
            Ok((KvOp::Batch(ops), args))
        }
        other => Err(Error::Usage(format!("no request {other}"))),
    }
}
