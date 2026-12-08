//! The program container (spec 6): what `platodb asm` writes to a
//! `.pbc` file and what the VM loads. A program is a name, a pool of
//! constants, typed registers, cursors and code. In bytes:
//!
//! ```text
//! magic "\0pbc" | version u16le | flags u16le | 5 sections | crc32c u32le
//! section = id:u8  length:varint  body
//! ```
//!
//! Chapter 13 adds a sixth section, present only when the program
//! declares its results: the name and type of each column it emits, what
//! SQLite's `sqlite3_column_name` and PostgreSQL's RowDescription tell a
//! client.
//!
//! Loading never trusts the bytes: `Program::decode` returns an error that
//! says what was wrong and at which offset, and never panics (spec 6.7).

use crate::op::{Arg, Instr, Op};
use platodb_format::{FormatError, Value, crc32c, row, varint};
use platodb_store::catalog;
use std::fmt;

pub const MAGIC: &[u8; 4] = b"\0pbc";
pub const VERSION: u16 = 1;

/// Limits a loaded program must respect (spec 6.7), so that a hostile
/// file cannot make the loader allocate without bound.
pub const MAX_REGS: usize = 65_535;
pub const MAX_CURSORS: usize = 255;
/// The pool is stored as one row (spec 3.1), so it has a row's limit.
pub const MAX_CONSTS: usize = row::MAX_COLUMNS as usize;
pub const MAX_CODE: usize = 1_000_000;

/// The type a register is declared with (spec 2.2). Any register may
/// also hold NULL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Bool = 1,
    Int = 2,
    Float = 3,
    Text = 4,
    Bytes = 5,
    Timestamp = 6,
    /// Chapter 16: a document (spec 2.1.8, 3.3).
    Json = 7,
}

pub const TYPES: [(Type, &str); 7] = [
    (Type::Bool, "bool"),
    (Type::Int, "int"),
    (Type::Float, "float"),
    (Type::Text, "text"),
    (Type::Bytes, "bytes"),
    (Type::Timestamp, "timestamp"),
    (Type::Json, "json"),
];

impl Type {
    pub fn name(self) -> &'static str {
        TYPES.iter().find(|t| t.0 == self).map_or("?", |t| t.1)
    }

    pub fn from_name(s: &str) -> Option<Type> {
        TYPES.iter().find(|t| t.1 == s).map(|t| t.0)
    }

    fn from_code(c: u8) -> Option<Type> {
        TYPES.iter().find(|t| t.0 as u8 == c).map(|t| t.0)
    }

    /// The type of a value; None for NULL, which every register takes.
    pub fn of(v: &Value) -> Option<Type> {
        Some(match v {
            Value::Null => return None,
            Value::Bool(_) => Type::Bool,
            Value::Int(_) => Type::Int,
            Value::Float(_) => Type::Float,
            Value::Text(_) => Type::Text,
            Value::Bytes(_) => Type::Bytes,
            Value::Timestamp(_) => Type::Timestamp,
            Value::Json(_) => Type::Json,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegDecl {
    pub ty: Type,
    /// Filled from the program's arguments, in register order.
    pub param: bool,
}

/// What a cursor may do (spec 2.3): only a `write` cursor can put or
/// delete, and only inside a write transaction. Chapter 14 adds the
/// sorter (spec 2.3.1): a cursor on no keyspace, over a private ordered
/// set of keys and rows that the run fills with `put` and then reads in
/// key order. Chapter 15 adds the hash table (spec 2.3.2): a cursor on
/// no keyspace that the run fills with `put` and then probes by key.
/// Chapter 16 adds the item cursor (spec 2.3.3): the items a JSON path
/// selects from one document, which `json_path` fills and `first`,
/// `next` and `value` read. Its declaration names the path where other
/// cursors name a keyspace. Chapter 19 adds the column cursor (spec
/// 2.3.4): on a table's column copy, it stands on a group of rows, and
/// its instructions read the group a column at a time. Chapter 23 adds
/// the group table (spec 2.3.5): hash aggregation, whose declaration
/// names the registers each group keeps where others name a keyspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Read = 0,
    Write = 1,
    Sort = 2,
    Hash = 3,
    Items = 4,
    Columns = 5,
    Group = 6,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Read => "read",
            Mode::Write => "write",
            Mode::Sort => "sort",
            Mode::Hash => "hash",
            Mode::Items => "items",
            Mode::Columns => "columns",
            Mode::Group => "group",
        }
    }

    /// A sorter, a hash table, an item cursor or a group table: a cursor
    /// the run fills itself, on no keyspace and in no tree.
    pub fn is_temp(self) -> bool {
        matches!(self, Mode::Sort | Mode::Hash | Mode::Items | Mode::Group)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CursorDecl {
    /// The keyspace's name: `kv`, `catalog`, or one the file's catalog
    /// names (chapter 12), looked up when a transaction begins.
    pub keyspace: String,
    pub mode: Mode,
}

/// Chapter 23: the `n` of a top-N sorter's name, `top n` (spec 2.3.1).
pub fn top_of(name: &str) -> Option<u64> {
    let n = name.strip_prefix("top ")?;
    n.parse::<u64>()
        .ok()
        .filter(|v| *v <= crate::sort::TOP_MAX && n == v.to_string())
}

/// One column of what a program emits (spec 6.6, chapter 13): a name
/// for the client and the type of the register each `emit` puts there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultCol {
    pub name: String,
    pub ty: Type,
}

/// Spec 6.6: a result's name is 1 to 64 bytes of UTF-8 with no control
/// character, so it fits on one line of assembly.
pub fn check_result_name(n: &str) -> Result<(), String> {
    if n.is_empty() || n.len() > 64 || n.chars().any(char::is_control) {
        return Err(format!(
            "result name {n:?}: 1 to 64 bytes, no control characters"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub consts: Vec<Value>,
    pub regs: Vec<RegDecl>,
    pub cursors: Vec<CursorDecl>,
    pub code: Vec<Instr>,
    /// What each `emit` hands out, if the program says (chapter 13);
    /// empty for a program that does not, as every program before did.
    pub results: Vec<ResultCol>,
}

/// A program that cannot be loaded: what was wrong, and at which offset
/// of the file (or, for an operand, in which instruction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    pub offset: usize,
    pub what: String,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "offset {}: {}", self.offset, self.what)
    }
}

impl std::error::Error for LoadError {}

fn bad(offset: usize, what: impl Into<String>) -> LoadError {
    LoadError {
        offset,
        what: what.into(),
    }
}

fn from_format(base: usize, e: FormatError) -> LoadError {
    bad(base, e.to_string())
}

const SEC_NAME: u8 = 1;
const SEC_CONSTS: u8 = 2;
const SEC_REGS: u8 = 3;
const SEC_CURSORS: u8 = 4;
const SEC_CODE: u8 = 5;
const SEC_RESULTS: u8 = 6;

fn section(out: &mut Vec<u8>, id: u8, body: &[u8]) {
    out.push(id);
    varint::put(out, body.len() as u64);
    out.extend_from_slice(body);
}

/// Appends one instruction: the opcode byte, then each operand slot it
/// uses as a varint (spec 6.5).
pub fn encode_instr(out: &mut Vec<u8>, ins: &Instr) {
    out.push(ins.op.code());
    for &slot in &ins.a[..slots(ins.op)] {
        varint::put(out, slot as u64);
    }
}

/// How many of the three slots an opcode's operands take.
pub fn slots(op: Op) -> usize {
    op.args()
        .iter()
        .map(|a| if *a == Arg::Regs { 2 } else { 1 })
        .sum()
}

impl Program {
    /// The bytes of a `.pbc` file. Every number is written in its one
    /// shortest form, so equal programs have equal bytes (spec 7.5).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        section(&mut out, SEC_NAME, self.name.as_bytes());
        section(&mut out, SEC_CONSTS, &row::encode(&self.consts));
        let mut b = Vec::new();
        varint::put(&mut b, self.regs.len() as u64);
        for r in &self.regs {
            b.push(r.ty as u8 | if r.param { 0x80 } else { 0 });
        }
        section(&mut out, SEC_REGS, &b);
        b.clear();
        varint::put(&mut b, self.cursors.len() as u64);
        for c in &self.cursors {
            b.push(c.mode as u8);
            varint::put(&mut b, c.keyspace.len() as u64);
            b.extend_from_slice(c.keyspace.as_bytes());
        }
        section(&mut out, SEC_CURSORS, &b);
        b.clear();
        varint::put(&mut b, self.code.len() as u64);
        for ins in &self.code {
            encode_instr(&mut b, ins);
        }
        section(&mut out, SEC_CODE, &b);
        // Only when there are results: a program that declares none has
        // the bytes it had before chapter 13.
        if !self.results.is_empty() {
            b.clear();
            varint::put(&mut b, self.results.len() as u64);
            for r in &self.results {
                b.push(r.ty as u8);
                varint::put(&mut b, r.name.len() as u64);
                b.extend_from_slice(r.name.as_bytes());
            }
            section(&mut out, SEC_RESULTS, &b);
        }
        let crc = crc32c::checksum(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// Loads a `.pbc` file: the container, then every operand of every
    /// instruction (spec 6.7).
    pub fn decode(bytes: &[u8]) -> Result<Program, LoadError> {
        if bytes.len() < 12 || &bytes[..4] != MAGIC {
            return Err(bad(0, "not a platodb program (bad magic)"));
        }
        let body = &bytes[..bytes.len() - 4];
        let stored = u32::from_le_bytes(
            bytes[bytes.len() - 4..].try_into().expect("4 bytes"),
        );
        let computed = crc32c::checksum(body);
        if stored != computed {
            return Err(bad(
                body.len(),
                format!(
                    "checksum mismatch (stored 0x{stored:08x}, computed \
                     0x{computed:08x})"
                ),
            ));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != VERSION {
            return Err(bad(4, format!("unknown program version {version}")));
        }
        if bytes[6] != 0 || bytes[7] != 0 {
            return Err(bad(6, "flags must be zero"));
        }
        let mut pos = 8;
        let (at, name) = take(body, &mut pos, SEC_NAME, "name")?;
        let name = std::str::from_utf8(name)
            .map_err(|_| bad(at, "program name is not UTF-8"))?
            .to_string();
        let (at, c) = take(body, &mut pos, SEC_CONSTS, "constants")?;
        let consts = row::decode(c).map_err(|e| from_format(at, e))?;
        let (at, r) = take(body, &mut pos, SEC_REGS, "registers")?;
        let regs = decode_regs(at, r)?;
        let (at, c) = take(body, &mut pos, SEC_CURSORS, "cursors")?;
        let cursors = decode_cursors(at, c)?;
        let (at, c) = take(body, &mut pos, SEC_CODE, "code")?;
        let code = decode_code(at, c)?;
        // The one optional section (chapter 13): results.
        let results = if body.get(pos) == Some(&SEC_RESULTS) {
            let (at, r) = take(body, &mut pos, SEC_RESULTS, "results")?;
            decode_results(at, r)?
        } else {
            Vec::new()
        };
        if pos != body.len() {
            return Err(bad(pos, "unexpected bytes after the last section"));
        }
        let p = Program {
            name,
            consts,
            regs,
            cursors,
            code,
            results,
        };
        p.check()
            .map_err(|(i, what)| bad(at, format!("instruction {i}: {what}")))?;
        Ok(p)
    }

    /// The checks every program passes before it runs, whether it came
    /// from bytes or from the assembler: limits, and every operand in
    /// range (spec 6.7). They keep the interpreter from indexing outside
    /// its arrays; they do not prove the program sensible (chapter 11).
    pub fn check(&self) -> Result<(), (usize, String)> {
        let limit = |n: usize, max: usize, what: &str| {
            if n > max {
                Err((0, format!("{n} {what}, the limit is {max}")))
            } else {
                Ok(())
            }
        };
        limit(self.consts.len(), MAX_CONSTS, "constants")?;
        limit(self.regs.len(), MAX_REGS, "registers")?;
        limit(self.cursors.len(), MAX_CURSORS, "cursors")?;
        limit(self.code.len(), MAX_CODE, "instructions")?;
        let ok = |b: u8| b.is_ascii_alphanumeric() || b"_.-".contains(&b);
        let n = self.name.as_bytes();
        if n.is_empty() || n.len() > 64 || !n.iter().all(|&b| ok(b)) {
            let what = "a program name is 1 to 64 of A-Z a-z 0-9 _ . -";
            return Err((0, what.to_string()));
        }
        // Only the name's spelling: whether the keyspace exists is a
        // question for the file's catalog, when the program runs (12).
        // A sorter has no keyspace, so no name (chapter 14).
        for c in &self.cursors {
            match c.mode {
                // Chapter 16: an item cursor's name is its JSON path,
                // which must parse (a bad one is refused at load time).
                Mode::Items => {
                    crate::jsonpath::Path::parse(&c.keyspace)
                        .map_err(|e| (0, format!("cursor path: {}", e.msg)))?;
                }
                Mode::Sort | Mode::Hash if c.keyspace.is_empty() => {}
                // Chapter 23: a top-N sorter's name is `top N`, and a
                // group table's the registers it keeps.
                Mode::Sort if top_of(&c.keyspace).is_some() => {}
                Mode::Group => {
                    crate::group::parse_run(&c.keyspace, self.regs.len())
                        .map_err(|e| (0, e))?;
                }
                Mode::Sort | Mode::Hash => {
                    let what = c.mode.name();
                    return Err((
                        0,
                        format!("a {what} cursor names no keyspace"),
                    ));
                }
                _ => catalog::check_name(&c.keyspace).map_err(|e| (0, e))?,
            }
        }
        limit(self.results.len(), MAX_CONSTS, "results")?;
        for r in &self.results {
            check_result_name(&r.name).map_err(|e| (0, e))?;
        }
        for (i, ins) in self.code.iter().enumerate() {
            self.check_operands(ins).map_err(|e| (i, e))?;
        }
        Ok(())
    }

    fn check_operands(&self, ins: &Instr) -> Result<(), String> {
        let mut slot = 0;
        for arg in ins.op.args() {
            let v = ins.a[slot] as usize;
            let (n, what) = match arg {
                Arg::Reg => (self.regs.len(), "register"),
                Arg::Cur => (self.cursors.len(), "cursor"),
                Arg::Const => (self.consts.len(), "constant"),
                Arg::Label => (self.code.len(), "jump target"),
                Arg::Num => (row::MAX_COLUMNS as usize, "column"),
                Arg::Mode => (2, "mode"),
                Arg::Regs => {
                    // In u64: on wasm32 a usize sum could wrap around.
                    let count = u64::from(ins.a[slot + 1]);
                    let end = v as u64 + count;
                    if count == 0 || end > self.regs.len() as u64 {
                        return Err(format!(
                            "registers {v}..{end} out of range"
                        ));
                    }
                    slot += 2;
                    continue;
                }
            };
            if v >= n {
                return Err(format!("{what} {v} out of range"));
            }
            slot += 1;
        }
        // Unused slots must be zero, so that one program has one encoding.
        if ins.a[slot..].iter().any(|&x| x != 0) {
            return Err("unused operand slot is not zero".into());
        }
        Ok(())
    }
}

/// One section: its id must be `id`; returns where its body starts and
/// the body, and moves `pos` past it.
fn take<'b>(
    body: &'b [u8],
    pos: &mut usize,
    id: u8,
    name: &str,
) -> Result<(usize, &'b [u8]), LoadError> {
    let start = *pos;
    match body.get(start) {
        Some(&got) if got == id => {}
        Some(&got) => {
            return Err(bad(
                start,
                format!("expected section {id} ({name}), found {got}"),
            ));
        }
        None => {
            return Err(bad(start, format!("missing section {name}")));
        }
    }
    *pos += 1;
    let len = varint::get(body, pos).map_err(|e| from_format(*pos, e))?;
    let end = pos
        .checked_add(usize::try_from(len).unwrap_or(usize::MAX))
        .filter(|&e| e <= body.len())
        .ok_or_else(|| bad(start, format!("section {name} is cut")))?;
    let s = (*pos, &body[*pos..end]);
    *pos = end;
    Ok(s)
}

fn decode_regs(at: usize, b: &[u8]) -> Result<Vec<RegDecl>, LoadError> {
    let mut pos = 0;
    let n = varint::get(b, &mut pos).map_err(|e| from_format(at, e))?;
    // Compared as u64: `as usize` would cut a large count on wasm32.
    if n != (b.len() - pos) as u64 {
        return Err(bad(at, format!("{n} registers in {} bytes", b.len())));
    }
    b[pos..]
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            let ty = Type::from_code(t & 0x7f).ok_or_else(|| {
                bad(at + pos + i, format!("register {i}: unknown type {t}"))
            })?;
            Ok(RegDecl {
                ty,
                param: t & 0x80 != 0,
            })
        })
        .collect()
}

fn decode_cursors(at: usize, b: &[u8]) -> Result<Vec<CursorDecl>, LoadError> {
    let mut pos = 0;
    let e = |pos: usize| move |e: FormatError| from_format(at + pos, e);
    let n = varint::get(b, &mut pos).map_err(e(pos))?;
    let mut out = Vec::new();
    for i in 0..n {
        let mode = match b.get(pos) {
            Some(0) => Mode::Read,
            Some(1) => Mode::Write,
            Some(2) => Mode::Sort,
            Some(3) => Mode::Hash,
            Some(4) => Mode::Items,
            Some(5) => Mode::Columns,
            Some(6) => Mode::Group,
            Some(m) => {
                return Err(bad(at + pos, format!("cursor {i}: mode {m}")));
            }
            None => return Err(bad(at + pos, "cursors are cut")),
        };
        pos += 1;
        let len = varint::get(b, &mut pos).map_err(e(pos))?;
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        let name = pos
            .checked_add(len)
            .and_then(|end| b.get(pos..end))
            .and_then(|s| std::str::from_utf8(s).ok())
            .ok_or_else(|| bad(at + pos, format!("cursor {i}: bad name")))?;
        pos += len;
        out.push(CursorDecl {
            keyspace: name.to_string(),
            mode,
        });
    }
    if pos != b.len() {
        return Err(bad(at + pos, "unexpected bytes after the cursors"));
    }
    Ok(out)
}

fn decode_results(at: usize, b: &[u8]) -> Result<Vec<ResultCol>, LoadError> {
    let mut pos = 0;
    let e = |pos: usize| move |e: FormatError| from_format(at + pos, e);
    let n = varint::get(b, &mut pos).map_err(e(pos))?;
    // An empty section is not written, so it is not accepted (one
    // program, one encoding).
    if n == 0 || n > MAX_CONSTS as u64 {
        return Err(bad(at, format!("{n} results")));
    }
    let mut out = Vec::new();
    for i in 0..n {
        let ty = b
            .get(pos)
            .and_then(|&t| Type::from_code(t))
            .ok_or_else(|| bad(at + pos, format!("result {i}: bad type")))?;
        pos += 1;
        let len = varint::get(b, &mut pos).map_err(e(pos))?;
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        let name = pos
            .checked_add(len)
            .and_then(|end| b.get(pos..end))
            .and_then(|s| std::str::from_utf8(s).ok())
            .ok_or_else(|| bad(at + pos, format!("result {i}: bad name")))?;
        pos += len;
        out.push(ResultCol {
            name: name.to_string(),
            ty,
        });
    }
    if pos != b.len() {
        return Err(bad(at + pos, "unexpected bytes after the results"));
    }
    Ok(out)
}

fn decode_code(at: usize, b: &[u8]) -> Result<Vec<Instr>, LoadError> {
    let mut pos = 0;
    let e = |pos: usize| move |e: FormatError| from_format(at + pos, e);
    let n = varint::get(b, &mut pos).map_err(e(pos))?;
    if n > MAX_CODE as u64 {
        return Err(bad(at, format!("{n} instructions, the limit is 1000000")));
    }
    let mut code = Vec::new();
    for i in 0..n {
        let start = pos;
        let Some(&byte) = b.get(pos) else {
            return Err(bad(at + pos, format!("instruction {i} is cut")));
        };
        let op = Op::from_code(byte).ok_or_else(|| {
            bad(
                at + pos,
                format!("instruction {i}: unknown opcode 0x{byte:02x}"),
            )
        })?;
        pos += 1;
        let mut a = [0u32; 3];
        for slot in a.iter_mut().take(slots(op)) {
            let v = varint::get(b, &mut pos).map_err(e(start))?;
            *slot = u32::try_from(v).map_err(|_| {
                bad(at + start, format!("instruction {i}: operand {v}"))
            })?;
        }
        code.push(Instr { op, a });
    }
    if pos != b.len() {
        return Err(bad(at + pos, "unexpected bytes after the code"));
    }
    Ok(code)
}
